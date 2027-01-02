use std::collections::BTreeMap;

use foundry_proto::factory::{
    FactoryBody, FactoryRecord, FactoryStatus, MachineHeld, RunEvent, RunId, SessionTurn,
};
use foundry_proto::hex::Hex;
use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::record::{AnyRecord, MachineSample, Record, Session, Terminal, Workspace};
use foundry_proto::settings::{Limits, Machine, SharedSettings};
use foundry_proto::state::{SessionState, TerminalState};
use foundry_proto::units::Bytes;
use tempfile::TempDir;

use super::factory::CatchUp;
use super::*;

fn open() -> (TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("foundry.db")).unwrap();
    (dir, store)
}

fn workspace(owner: MachineId, version: u64) -> AnyRecord {
    AnyRecord::Workspace(Record {
        owner,
        version,
        deleted: false,
        body: Workspace {
            id: WorkspaceId(uuid::Uuid::from_u128(1)),
            project: ProjectId(uuid::Uuid::from_u128(2)),
            name: "fix login".into(),
            branch: "fix-login".into(),
            base: "main".into(),
            setup: None,
        },
    })
}

fn terminal(owner: MachineId, version: u64) -> AnyRecord {
    AnyRecord::Terminal(Record {
        owner,
        version,
        deleted: false,
        body: Terminal {
            id: TerminalId(uuid::Uuid::from_u128(3)),
            workspace: WorkspaceId(uuid::Uuid::from_u128(1)),
            state: TerminalState::Running,
            exit_code: None,
        },
    })
}

fn session(owner: MachineId, version: u64) -> AnyRecord {
    AnyRecord::Session(Record {
        owner,
        version,
        deleted: false,
        body: Session {
            id: SessionId(uuid::Uuid::from_u128(4)),
            workspace: WorkspaceId(uuid::Uuid::from_u128(1)),
            terminal: TerminalId(uuid::Uuid::from_u128(3)),
            model: "claude-opus-5-5".into(),
            state: SessionState::Working,
            ..Session::fixture()
        },
    })
}

fn sample(owner: MachineId, version: u64) -> AnyRecord {
    AnyRecord::MachineSample(Record {
        owner,
        version,
        deleted: false,
        body: MachineSample {
            load_per_core: 0.5,
            free_memory: Bytes(1 << 30),
            free_data_volume: Bytes(1 << 35),
            sessions: 2,
            ..MachineSample::fixture()
        },
    })
}

fn every_kind(owner: MachineId, version: u64) -> Vec<AnyRecord> {
    vec![
        workspace(owner, version),
        terminal(owner, version),
        session(owner, version),
        sample(owner, version),
    ]
}

fn deleted(record: AnyRecord) -> AnyRecord {
    match record {
        AnyRecord::Workspace(r) => AnyRecord::Workspace(Record { deleted: true, ..r }),
        AnyRecord::Terminal(r) => AnyRecord::Terminal(Record { deleted: true, ..r }),
        AnyRecord::Session(r) => AnyRecord::Session(Record { deleted: true, ..r }),
        AnyRecord::MachineSample(r) => AnyRecord::MachineSample(Record { deleted: true, ..r }),
    }
}

fn everything(store: &Store) -> Vec<AnyRecord> {
    let mut all = Vec::new();
    for owner in store.versions().unwrap().into_keys() {
        all.extend(store.since(owner, 0).unwrap());
    }
    all
}

fn settings(seq: u64) -> SharedSettings {
    let mac = MachineId(uuid::Uuid::from_u128(10));
    SharedSettings {
        seq,
        machines: vec![Machine {
            id: mac,
            name: "trilogy-mac".into(),
            address: "100.64.0.1".into(),
            key: Hex::default(),
        }],
        priority: vec![mac],
        projects: vec![],
        limits: [(
            mac,
            Limits {
                max_sessions: 6,
                max_load_per_core: 1.0,
                min_free_disk: Bytes(1 << 34),
            },
        )]
        .into(),
        ..SharedSettings::default()
    }
}

#[test]
fn a_record_from_its_owner_is_stored_for_every_kind() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    for record in every_kind(owner, 1) {
        assert_eq!(
            store.apply(&record, owner).unwrap(),
            Applied::Stored,
            "{record:?}"
        );
    }
    assert_eq!(everything(&store).len(), 4);
}

#[test]
fn a_record_from_a_machine_that_is_not_its_owner_is_not_owner_and_stores_nothing() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let other = MachineId::random();
    for record in every_kind(owner, 1) {
        assert_eq!(
            store.apply(&record, other).unwrap(),
            Applied::NotOwner,
            "{record:?}"
        );
    }
    assert!(everything(&store).is_empty());
    assert!(store.versions().unwrap().is_empty());
}

#[test]
fn a_record_that_takes_over_another_owners_record_is_not_owner_and_changes_nothing() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let thief = MachineId::random();
    for record in [workspace(owner, 3), terminal(owner, 3), session(owner, 3)] {
        store.apply(&record, owner).unwrap();
    }
    let before = everything(&store);
    for record in [workspace(thief, 9), terminal(thief, 9), session(thief, 9)] {
        assert_eq!(
            store.apply(&record, thief).unwrap(),
            Applied::NotOwner,
            "{record:?}"
        );
    }
    assert_eq!(everything(&store), before);
    assert!(!store.versions().unwrap().contains_key(&thief));
}

#[test]
fn an_equal_or_lower_version_is_stale_and_changes_nothing() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    for record in every_kind(owner, 5) {
        store.apply(&record, owner).unwrap();
    }
    let before = everything(&store);
    for version in [5, 4, 0] {
        for record in every_kind(owner, version) {
            let changed = deleted(record);
            assert_eq!(
                store.apply(&changed, owner).unwrap(),
                Applied::Stale,
                "{changed:?}"
            );
        }
    }
    assert_eq!(everything(&store), before);
}

#[test]
fn a_higher_version_replaces_the_stored_one() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    store.apply(&workspace(owner, 1), owner).unwrap();
    let newer = deleted(workspace(owner, 2));
    assert_eq!(store.apply(&newer, owner).unwrap(), Applied::Stored);
    assert_eq!(store.since(owner, 0).unwrap(), vec![newer]);
}

#[test]
fn applying_the_same_record_twice_changes_nothing() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    for record in every_kind(owner, 2) {
        assert_eq!(store.apply(&record, owner).unwrap(), Applied::Stored);
        let once = everything(&store);
        let versions = store.versions().unwrap();
        assert_eq!(store.apply(&record, owner).unwrap(), Applied::Stale);
        assert_eq!(everything(&store), once);
        assert_eq!(store.versions().unwrap(), versions);
    }
}

#[test]
fn a_deleted_record_stays_deleted_when_an_older_live_version_arrives() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    for record in every_kind(owner, 1) {
        store.apply(&record, owner).unwrap();
    }
    let tombstones: Vec<_> = every_kind(owner, 8).into_iter().map(deleted).collect();
    for record in &tombstones {
        assert_eq!(store.apply(record, owner).unwrap(), Applied::Stored);
    }
    for record in every_kind(owner, 7) {
        assert_eq!(store.apply(&record, owner).unwrap(), Applied::Stale);
    }
    let mut kept = store.since(owner, 0).unwrap();
    kept.sort_by_key(|r| format!("{r:?}"));
    let mut expected = tombstones;
    expected.sort_by_key(|r| format!("{r:?}"));
    assert_eq!(kept, expected);
}

#[test]
fn a_deleted_record_that_arrives_first_is_kept_so_an_older_live_one_cannot_revive_it() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let tombstone = deleted(workspace(owner, 8));
    assert_eq!(store.apply(&tombstone, owner).unwrap(), Applied::Stored);
    assert_eq!(
        store.apply(&workspace(owner, 3), owner).unwrap(),
        Applied::Stale
    );
    assert_eq!(store.since(owner, 0).unwrap(), vec![tombstone]);
}

#[test]
fn since_gives_one_owners_records_above_a_version_in_version_order() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let other = MachineId::random();
    // Applied out of version order: the order out must come from the version alone.
    store.apply(&session(owner, 9), owner).unwrap();
    store.apply(&workspace(owner, 4), owner).unwrap();
    store.apply(&terminal(owner, 6), owner).unwrap();
    store.apply(&sample(other, 50), other).unwrap();
    // Without the index the rows come back in the order they went in (9, 4, 6), so only
    // the query itself can put them in version order.
    store
        .db
        .conn()
        .execute("DROP INDEX records_by_owner", [])
        .unwrap();

    assert_eq!(
        store.since(owner, 0).unwrap(),
        vec![workspace(owner, 4), terminal(owner, 6), session(owner, 9)]
    );
    assert_eq!(
        store.since(owner, 4).unwrap(),
        vec![terminal(owner, 6), session(owner, 9)]
    );
    assert!(store.since(owner, 9).unwrap().is_empty());
    assert!(store.since(owner, u64::MAX).unwrap().is_empty());
    assert_eq!(store.since(other, 0).unwrap(), vec![sample(other, 50)]);
    assert!(store.since(MachineId::random(), 0).unwrap().is_empty());
}

#[test]
fn since_limited_gives_at_most_limit_records_lowest_versions_first() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    store.apply(&session(owner, 9), owner).unwrap();
    store.apply(&workspace(owner, 4), owner).unwrap();
    store.apply(&terminal(owner, 6), owner).unwrap();

    assert_eq!(
        store.since_limited(owner, 0, 2).unwrap(),
        vec![workspace(owner, 4), terminal(owner, 6)]
    );
    assert_eq!(
        store.since_limited(owner, 6, 2).unwrap(),
        vec![session(owner, 9)]
    );
    assert!(store.since_limited(owner, 0, 0).unwrap().is_empty());
    assert!(store.since_limited(owner, 9, 2).unwrap().is_empty());
}

/// A row this build cannot read past the limit does not stop the rows below it.
#[test]
fn since_limited_reads_only_the_rows_it_gives() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    store.apply(&workspace(owner, 1), owner).unwrap();
    store.apply(&terminal(owner, 2), owner).unwrap();
    insert_unreadable(&store, owner, 3, "printer", "{}");

    assert_eq!(
        store.since_limited(owner, 0, 2).unwrap(),
        vec![workspace(owner, 1), terminal(owner, 2)]
    );
    assert!(matches!(
        store.since_limited(owner, 2, 2),
        Err(StoreError::Json(_))
    ));
}

/// One workspace is read by its key: a row this build cannot read elsewhere does not stop it.
#[test]
fn workspace_gives_one_workspace_by_its_id_deleted_or_not() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let AnyRecord::Workspace(live) = workspace(owner, 1) else {
        unreachable!()
    };
    let id = live.body.id;
    assert_eq!(store.workspace(id).unwrap(), None);

    store.apply(&workspace(owner, 1), owner).unwrap();
    // A terminal under the same id is another record.
    let mut same_id = terminal(owner, 2);
    if let AnyRecord::Terminal(r) = &mut same_id {
        r.body.id = TerminalId(id.0);
    }
    store.apply(&same_id, owner).unwrap();
    insert_unreadable(&store, owner, 3, "printer", "{}");
    assert_eq!(store.workspace(id).unwrap(), Some(live.clone()));

    store.apply(&deleted(workspace(owner, 4)), owner).unwrap();
    let held = store.workspace(id).unwrap().unwrap();
    assert!(held.deleted);
    assert_eq!(held.version, 4);
    assert_eq!(
        store
            .workspace(WorkspaceId(uuid::Uuid::from_u128(99)))
            .unwrap(),
        None
    );
}

/// One terminal is read by its key: a row this build cannot read elsewhere does not stop it.
#[test]
fn terminal_gives_one_terminal_by_its_id_deleted_or_not() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let AnyRecord::Terminal(live) = terminal(owner, 2) else {
        unreachable!()
    };
    let id = live.body.id;
    assert_eq!(store.terminal(id).unwrap(), None);

    // A workspace under the same id is another record. It goes in first, so a read that
    // ignored the kind would find it before the terminal.
    let mut same_id = workspace(owner, 1);
    if let AnyRecord::Workspace(r) = &mut same_id {
        r.body.id = WorkspaceId(id.0);
    }
    store.apply(&same_id, owner).unwrap();
    store.apply(&terminal(owner, 2), owner).unwrap();
    insert_unreadable(&store, owner, 3, "printer", "{}");
    assert_eq!(store.terminal(id).unwrap(), Some(live.clone()));

    store.apply(&deleted(terminal(owner, 4)), owner).unwrap();
    let held = store.terminal(id).unwrap().unwrap();
    assert!(held.deleted);
    assert_eq!(held.version, 4);
    assert_eq!(
        store
            .terminal(TerminalId(uuid::Uuid::from_u128(99)))
            .unwrap(),
        None
    );

    // The one row this build cannot read is an error, not an absent terminal.
    store
        .db
        .conn()
        .execute(
            "UPDATE records SET record = '{}' WHERE kind = 'terminal' AND id = ?1",
            params![id.to_string()],
        )
        .unwrap();
    assert!(matches!(store.terminal(id), Err(StoreError::Json(_))));
}

/// The terminals of one workspace are read without the owner's other records, deleted ones
/// included, lowest version first.
#[test]
fn terminals_in_gives_one_workspaces_terminals_from_one_owner() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let other = MachineId::random();
    let in_workspace = |id: u128, workspace: u128, owner: MachineId, version: u64| {
        let AnyRecord::Terminal(mut r) = terminal(owner, version) else {
            unreachable!()
        };
        r.body.id = TerminalId(uuid::Uuid::from_u128(id));
        r.body.workspace = WorkspaceId(uuid::Uuid::from_u128(workspace));
        r
    };
    let first = in_workspace(10, 1, owner, 1);
    let elsewhere = in_workspace(11, 2, owner, 2);
    let mut second = in_workspace(12, 1, owner, 3);
    second.deleted = true;
    let not_owned = in_workspace(13, 1, other, 1);
    for r in [&first, &elsewhere, &second] {
        store.apply(&AnyRecord::Terminal(r.clone()), owner).unwrap();
    }
    store
        .apply(&AnyRecord::Terminal(not_owned.clone()), other)
        .unwrap();
    store.apply(&workspace(owner, 4), owner).unwrap();
    insert_unreadable(&store, owner, 5, "printer", "{}");

    let one = WorkspaceId(uuid::Uuid::from_u128(1));
    assert_eq!(store.terminals_in(owner, one).unwrap(), vec![first, second]);
    assert_eq!(store.terminals_in(other, one).unwrap(), vec![not_owned]);
    let none = WorkspaceId(uuid::Uuid::from_u128(98));
    assert!(store.terminals_in(owner, none).unwrap().is_empty());
}

/// The workspaces not deleted, from every owner, read without the other kinds: a row of
/// another kind this build cannot read does not stop it.
#[test]
fn live_workspaces_gives_every_owners_workspaces_not_deleted_and_reads_no_other_kind() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let other = MachineId::random();
    let numbered = |id: u128, owner: MachineId, version: u64| {
        let AnyRecord::Workspace(mut r) = workspace(owner, version) else {
            unreachable!()
        };
        r.body.id = WorkspaceId(uuid::Uuid::from_u128(id));
        r
    };
    assert!(store.live_workspaces().unwrap().is_empty());

    let mine = numbered(20, owner, 1);
    let mut archived = numbered(21, owner, 2);
    archived.deleted = true;
    let theirs = numbered(22, other, 3);
    for r in [&mine, &archived] {
        store
            .apply(&AnyRecord::Workspace(r.clone()), owner)
            .unwrap();
    }
    store
        .apply(&AnyRecord::Workspace(theirs.clone()), other)
        .unwrap();
    store.apply(&terminal(owner, 4), owner).unwrap();
    store.apply(&session(other, 5), other).unwrap();
    insert_unreadable(&store, owner, 6, "printer", "{}");

    assert_eq!(store.live_workspaces().unwrap(), vec![mine, theirs]);
}

#[test]
fn versions_gives_the_highest_version_held_per_owner() {
    let (_dir, mut store) = open();
    assert!(store.versions().unwrap().is_empty());
    let a = MachineId::random();
    let b = MachineId::random();
    store.apply(&workspace(a, 3), a).unwrap();
    store.apply(&session(a, 11), a).unwrap();
    store.apply(&sample(b, 2), b).unwrap();
    store.apply(&sample(b, 5), b).unwrap();
    assert_eq!(store.versions().unwrap(), BTreeMap::from([(a, 11), (b, 5)]));
}

#[test]
fn one_machine_sample_is_kept_per_owner() {
    let (_dir, mut store) = open();
    let a = MachineId::random();
    let b = MachineId::random();
    store.apply(&sample(a, 1), a).unwrap();
    store.apply(&sample(b, 1), b).unwrap();
    store.apply(&sample(a, 2), a).unwrap();
    assert_eq!(store.since(a, 0).unwrap(), vec![sample(a, 2)]);
    assert_eq!(store.since(b, 0).unwrap(), vec![sample(b, 1)]);
}

#[test]
fn records_of_different_kinds_with_the_same_id_are_kept_apart() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let id = uuid::Uuid::from_u128(77);
    let AnyRecord::Workspace(mut w) = workspace(owner, 1) else {
        unreachable!()
    };
    w.body.id = WorkspaceId(id);
    let AnyRecord::Terminal(mut t) = terminal(owner, 2) else {
        unreachable!()
    };
    t.body.id = TerminalId(id);
    store.apply(&AnyRecord::Workspace(w), owner).unwrap();
    store.apply(&AnyRecord::Terminal(t), owner).unwrap();
    assert_eq!(store.since(owner, 0).unwrap().len(), 2);
}

#[test]
fn records_survive_reopening_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("foundry.db");
    let owner = MachineId::random();
    {
        let mut store = Store::open(&path).unwrap();
        store.apply(&workspace(owner, 4), owner).unwrap();
        assert!(store.apply_settings(settings(3)).unwrap());
    }
    let store = Store::open(&path).unwrap();
    assert_eq!(store.since(owner, 0).unwrap(), vec![workspace(owner, 4)]);
    assert_eq!(store.settings().unwrap(), settings(3));
}

#[test]
fn own_next_version_only_goes_up_including_across_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("foundry.db");
    let mut seen = Vec::new();
    {
        let mut store = Store::open(&path).unwrap();
        seen.push(store.own_next_version().unwrap());
        seen.push(store.own_next_version().unwrap());
    }
    let mut store = Store::open(&path).unwrap();
    seen.push(store.own_next_version().unwrap());
    assert!(seen[0] > 0, "{seen:?}");
    assert!(seen.windows(2).all(|w| w[1] > w[0]), "{seen:?}");
}

#[test]
fn settings_start_empty() {
    let (_dir, store) = open();
    assert_eq!(store.settings().unwrap(), SharedSettings::default());
}

#[test]
fn settings_with_a_higher_seq_are_accepted() {
    let (_dir, mut store) = open();
    assert!(store.apply_settings(settings(1)).unwrap());
    assert_eq!(store.settings().unwrap(), settings(1));
    assert!(store.apply_settings(settings(2)).unwrap());
    assert_eq!(store.settings().unwrap(), settings(2));
}

#[test]
fn settings_with_a_lower_or_equal_seq_are_refused() {
    let (_dir, mut store) = open();
    assert!(
        !store.apply_settings(settings(0)).unwrap(),
        "seq 0 on an empty store"
    );
    assert_eq!(store.settings().unwrap(), SharedSettings::default());
    assert!(store.apply_settings(settings(5)).unwrap());
    for seq in [5, 4, 0] {
        let mut older = settings(seq);
        older.projects.clear();
        older.priority.clear();
        assert!(!store.apply_settings(older).unwrap(), "seq {seq}");
    }
    assert_eq!(store.settings().unwrap(), settings(5));
}

#[test]
fn a_version_sqlite_cannot_hold_is_an_error_that_stores_nothing() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let error = store.apply(&workspace(owner, u64::MAX), owner).unwrap_err();
    assert!(error.to_string().contains(&u64::MAX.to_string()), "{error}");
    assert!(everything(&store).is_empty());
    let error = store.apply_settings(settings(u64::MAX)).unwrap_err();
    assert!(error.to_string().contains(&u64::MAX.to_string()), "{error}");
    assert_eq!(store.settings().unwrap(), SharedSettings::default());
}

#[test]
fn migrations_run_on_an_empty_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("foundry.db");
    std::fs::File::create(&path).unwrap();
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len());
    let owner = MachineId::random();
    assert_eq!(
        store.apply(&workspace(owner, 1), owner).unwrap(),
        Applied::Stored
    );
    assert!(store.apply_settings(settings(1)).unwrap());
}

#[test]
fn the_index_step_runs_over_rows_an_older_build_left_and_that_build_still_opens_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("foundry.db");
    let owner = MachineId::random();
    let run = run_id("rawphp/softfac", 2, 1);
    let raw_factory = |conn: &rusqlite::Connection,
                       kind: &str,
                       id: &str,
                       version: i64,
                       record: &str| {
        conn.execute(
            "INSERT INTO factory_records (kind, id, owner, version, record) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![kind, id, owner.to_string(), version, record],
        )
        .unwrap();
    };
    {
        let mut conn = rusqlite::Connection::open(&path).unwrap();
        migrate(&mut conn, 5).unwrap();
        let mut old = Store {
            db: db::Db::new(conn),
            usage_rollup: RefCell::new(None),
            settings_cache: RefCell::new(None),
            faults: Default::default(),
        };
        old.apply(&workspace(owner, 1), owner).unwrap();
        let AnyRecord::Workspace(mut gone) = workspace(owner, 2) else {
            unreachable!()
        };
        gone.deleted = true;
        gone.body.id = WorkspaceId(uuid::Uuid::from_u128(9));
        old.apply(&AnyRecord::Workspace(gone), owner).unwrap();
        old.apply(&session(owner, 3), owner).unwrap();
        insert_unreadable(&old, owner, 4, "printer", "not json");
        old.apply_factory(&run_event(owner, 1, &run, 1, 1), owner)
            .unwrap();
        raw_factory(old.db.conn(), "run_event", "zz/not-json", 2, "not json");
        raw_factory(old.db.conn(), "host_session", "h", 7, "{}");
        raw_factory(old.db.conn(), "host_workspace", "w", 5, "not json");
    }
    let store = Store::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len());
    let live: Vec<_> = store
        .live_workspaces()
        .unwrap()
        .into_iter()
        .map(|r| r.body.id)
        .collect();
    assert_eq!(live, [WorkspaceId(uuid::Uuid::from_u128(1))]);
    assert_eq!(store.live_session_count(owner).unwrap(), 1);
    assert_eq!(store.relay_versions().unwrap(), [(owner, 7)].into());
    assert_eq!(
        store.runs_of("rawphp/softfac").unwrap(),
        std::slice::from_ref(&run)
    );
    assert!(store.run_has_event(&run, "step_changed").unwrap());
    drop(store);

    let mut conn = rusqlite::Connection::open(&path).unwrap();
    migrate(&mut conn, 5).unwrap();
    assert_eq!(user_version(&conn).unwrap(), MIGRATIONS.len());
    let mut older = Store {
        db: db::Db::new(conn),
        usage_rollup: RefCell::new(None),
        settings_cache: RefCell::new(None),
        faults: Default::default(),
    };
    let AnyRecord::Workspace(mut gone) = workspace(owner, 10) else {
        unreachable!()
    };
    gone.deleted = true;
    assert_eq!(
        older.apply(&AnyRecord::Workspace(gone), owner).unwrap(),
        Applied::Stored
    );
    let workspaces: i64 = older
        .db
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM records WHERE kind = 'workspace' AND owner = ?1",
            [owner.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(workspaces, 2);
    drop(older);
    assert!(
        Store::open(&path)
            .unwrap()
            .live_workspaces()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn migrations_run_on_every_earlier_schema_and_keep_what_it_held() {
    for earlier in 0..MIGRATIONS.len() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("foundry.db");
        {
            let mut conn = rusqlite::Connection::open(&path).unwrap();
            migrate(&mut conn, earlier).unwrap();
            assert_eq!(user_version(&conn).unwrap(), earlier);
            conn.execute("CREATE TABLE kept_by_the_test (x INTEGER)", [])
                .unwrap();
            conn.execute("INSERT INTO kept_by_the_test VALUES (42)", [])
                .unwrap();
        }
        let mut store = Store::open(&path).unwrap();
        assert_eq!(
            store.schema_version().unwrap(),
            MIGRATIONS.len(),
            "from {earlier}"
        );
        let kept: i64 = store
            .db
            .conn()
            .query_row("SELECT x FROM kept_by_the_test", [], |row| row.get(0))
            .unwrap();
        assert_eq!(kept, 42, "from {earlier}");
        let owner = MachineId::random();
        assert_eq!(
            store.apply(&sample(owner, 1), owner).unwrap(),
            Applied::Stored
        );
    }
}

#[test]
fn a_store_opens_in_the_write_ahead_log_with_full_sync() {
    let logged = crate::test_log::Logged::default();
    let capture = logged.capture();
    let (_dir, store) = open();
    drop(capture);
    let journal: String = store
        .db
        .conn()
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .unwrap();
    let synchronous: i64 = store
        .db
        .conn()
        .pragma_query_value(None, "synchronous", |row| row.get(0))
        .unwrap();
    assert_eq!(journal, "wal");
    assert_eq!(synchronous, 2);
    assert_eq!(logged.text(), "", "nothing to warn about");
}

#[test]
fn a_store_in_the_rollback_journal_keeps_its_records_and_moves_to_the_write_ahead_log() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("foundry.db");
    let owner = MachineId::random();
    {
        // What the build before the write-ahead log left: the rollback journal, the schema and
        // a record written through it.
        let mut conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch("PRAGMA journal_mode = DELETE; PRAGMA temp_store = MEMORY;")
            .unwrap();
        migrate(&mut conn, MIGRATIONS.len()).unwrap();
        let mut old = Store {
            db: db::Db::new(conn),
            usage_rollup: RefCell::new(None),
            settings_cache: RefCell::new(None),
            faults: Default::default(),
        };
        assert_eq!(
            old.apply(&workspace(owner, 3), owner).unwrap(),
            Applied::Stored
        );
    }
    let journal = |path: &Path| -> String {
        rusqlite::Connection::open(path)
            .unwrap()
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap()
    };
    assert_eq!(journal(&path), "delete");

    let store = Store::open(&path).unwrap();
    drop(store);
    let store = Store::open(&path).unwrap();

    assert_eq!(store.since(owner, 0).unwrap(), vec![workspace(owner, 3)]);
    assert_eq!(journal(&path), "wal");
}

#[test]
fn a_store_the_previous_build_reopens_stays_in_the_write_ahead_log_with_full_sync() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("foundry.db");
    drop(Store::open(&path).unwrap());

    // How the build before the write-ahead log opens the file, after a rollback: it sets no
    // journal mode and leaves synchronous at SQLite's default.
    let previous = rusqlite::Connection::open(&path).unwrap();
    previous
        .execute_batch("PRAGMA temp_store = MEMORY;")
        .unwrap();
    let journal: String = previous
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .unwrap();
    let synchronous: i64 = previous
        .pragma_query_value(None, "synchronous", |row| row.get(0))
        .unwrap();

    assert_eq!(journal, "wal");
    assert_eq!(
        synchronous, 2,
        "the previous build still syncs every commit"
    );
}

#[test]
fn a_store_that_cannot_use_the_write_ahead_log_says_so_and_still_opens() {
    let logged = crate::test_log::Logged::default();
    let _capture = logged.capture();

    // SQLite keeps an in-memory database out of the write-ahead log.
    let mut store = Store::open(":memory:").unwrap();

    let owner = MachineId::random();
    assert_eq!(
        store.apply(&workspace(owner, 1), owner).unwrap(),
        Applied::Stored
    );
    let text = logged.text();
    assert!(
        text.contains("WARN") && text.contains("write-ahead log") && text.contains("memory"),
        "logged: {text}"
    );
}

#[test]
fn a_store_refusing_writes_fails_them_keeps_reads_and_takes_writes_again_after() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    store.apply(&workspace(owner, 1), owner).unwrap();

    store.refuse_writes(true);
    let refused = store.apply(&workspace(owner, 2), owner);
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(store.since(owner, 0).unwrap(), vec![workspace(owner, 1)]);

    store.refuse_writes(false);
    assert_eq!(
        store.apply(&workspace(owner, 2), owner).unwrap(),
        Applied::Stored
    );
}

#[test]
fn reopening_a_current_file_runs_no_migration_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("foundry.db");
    let owner = MachineId::random();
    Store::open(&path)
        .unwrap()
        .apply(&workspace(owner, 2), owner)
        .unwrap();
    let store = Store::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len());
    assert_eq!(store.since(owner, 0).unwrap(), vec![workspace(owner, 2)]);
}

#[test]
fn a_file_a_newer_build_migrated_opens_and_keeps_working() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("foundry.db");
    let newer = MIGRATIONS.len() + 1;
    let owner = MachineId::random();
    Store::open(&path)
        .unwrap()
        .apply(&workspace(owner, 1), owner)
        .unwrap();
    {
        // What a newer build's extra step leaves: a table of its own, a nullable column on
        // every existing table and a higher count.
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE added_by_a_newer_build (x INTEGER);
             ALTER TABLE records ADD COLUMN added_later TEXT;
             ALTER TABLE own_version ADD COLUMN added_later TEXT;
             ALTER TABLE settings ADD COLUMN added_later TEXT;",
        )
        .unwrap();
        conn.execute("INSERT INTO added_by_a_newer_build VALUES (42)", [])
            .unwrap();
        conn.pragma_update(None, "user_version", newer as i64)
            .unwrap();
    }
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), newer);
    let added: i64 = store
        .db
        .conn()
        .query_row("SELECT x FROM added_by_a_newer_build", [], |row| row.get(0))
        .unwrap();
    assert_eq!(added, 42);
    assert_eq!(
        store.apply(&terminal(owner, 2), owner).unwrap(),
        Applied::Stored
    );
    assert_eq!(
        store.since(owner, 0).unwrap(),
        vec![workspace(owner, 1), terminal(owner, 2)]
    );
    assert_eq!(store.own_next_version().unwrap(), 1);
    assert!(store.apply_settings(settings(1)).unwrap());
    assert_eq!(store.settings().unwrap(), settings(1));
}

/// The rule on [`MIGRATIONS`], checked: every step after the first only adds, and nothing it
/// adds refuses a write an older build makes or asks a newer build to count on a backfill.
#[test]
fn every_later_migration_step_only_adds() {
    for (at, step) in MIGRATIONS.iter().enumerate().skip(1) {
        if let Err(statement) = adds_only(step) {
            panic!("step {} breaks the rule on MIGRATIONS: {statement}", at + 1);
        }
    }
}

#[test]
fn the_add_only_check_refuses_what_an_older_build_cannot_live_with() {
    for step in [
        "DROP TABLE settings",
        "DROP INDEX records_by_owner",
        "ALTER TABLE records RENAME TO kept",
        "ALTER TABLE records RENAME COLUMN record TO body",
        "ALTER TABLE records DROP COLUMN record",
        "ALTER TABLE records ADD COLUMN origin TEXT NOT NULL DEFAULT ''",
        "ALTER TABLE records ADD COLUMN origin TEXT UNIQUE",
        "ALTER TABLE records ADD COLUMN origin TEXT CHECK (origin <> '')",
        "ALTER TABLE records ADD COLUMN origin TEXT REFERENCES machines (id)",
        "ALTER TABLE records ADD COLUMN origin TEXT PRIMARY KEY",
        "CREATE UNIQUE INDEX one_per_version ON records (owner, version)",
        "CREATE TRIGGER no_old_writes BEFORE INSERT ON records BEGIN SELECT 1; END",
        "UPDATE records SET version = version + 1",
        "DELETE FROM records",
        "CREATE INDEX records_by_kind ON records (kind); UPDATE records SET kind = 'x'",
    ] {
        assert!(adds_only(step).is_err(), "{step}");
    }
    for step in [
        "CREATE TABLE notes (id TEXT NOT NULL PRIMARY KEY, body TEXT NOT NULL)",
        "CREATE INDEX records_by_kind ON records (kind)",
        "alter table records add column origin text",
        "ALTER TABLE records ADD origin TEXT DEFAULT ''",
        "CREATE TABLE notes (id TEXT);\n  CREATE INDEX notes_by_id ON notes (id);",
    ] {
        assert_eq!(adds_only(step), Ok(()), "{step}");
    }
}

/// Reads a step as statements split on `;` and allows only the three the rule names: a new
/// table, a non-unique index and a nullable column with no constraint. Gives back the first
/// statement that is anything else.
fn adds_only(step: &str) -> Result<(), String> {
    for statement in step.split(';') {
        let statement = statement
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_uppercase();
        let column = statement
            .strip_prefix("ALTER TABLE ")
            .and_then(|rest| rest.split_once(" ADD "))
            .map(|(_, column)| column);
        let allowed = statement.is_empty()
            || statement.starts_with("CREATE TABLE ")
            || statement.starts_with("CREATE INDEX ")
            || column.is_some_and(|column| {
                !["NOT NULL", "UNIQUE", "CHECK", "REFERENCES", "PRIMARY KEY"]
                    .iter()
                    .any(|constraint| column.contains(constraint))
            });
        if !allowed {
            return Err(statement);
        }
    }
    Ok(())
}

/// Puts a row this build cannot read into the store, as a newer build would have left it.
fn insert_unreadable(store: &Store, owner: MachineId, version: u64, kind: &str, body: &str) {
    store
        .db
        .conn()
        .execute(
            "INSERT INTO records (kind, id, owner, version, record) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                kind,
                format!("unreadable-{version}"),
                owner.to_string(),
                version as i64,
                format!(
                    r#"{{"kind":"{kind}","owner":"{owner}","version":{version},"deleted":false,"body":{body}}}"#
                )
            ],
        )
        .unwrap();
}

/// A row this build cannot read can only come from a newer build before a rollback. `since`
/// says so with an error instead of giving the owner's records with a version missing.
/// Reading such rows after a rollback belongs to sync (task 12) and rollback (task 18).
#[test]
fn since_fails_on_a_kind_this_build_does_not_know() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    store.apply(&workspace(owner, 1), owner).unwrap();
    insert_unreadable(&store, owner, 2, "printer", "{}");
    store.apply(&session(owner, 3), owner).unwrap();
    assert!(matches!(store.since(owner, 0), Err(StoreError::Json(_))));
    assert!(matches!(store.since(owner, 1), Err(StoreError::Json(_))));
    assert_eq!(store.since(owner, 2).unwrap(), vec![session(owner, 3)]);
}

#[test]
fn since_fails_on_a_known_kind_with_a_state_this_build_does_not_know() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    store.apply(&workspace(owner, 1), owner).unwrap();
    let mut body = serde_json::to_value(match session(owner, 2) {
        AnyRecord::Session(r) => r.body,
        _ => unreachable!(),
    })
    .unwrap();
    body["state"] = serde_json::json!("dreaming");
    insert_unreadable(&store, owner, 2, "session", &body.to_string());
    store.apply(&terminal(owner, 3), owner).unwrap();
    assert!(matches!(store.since(owner, 0), Err(StoreError::Json(_))));
    assert_eq!(store.since(owner, 2).unwrap(), vec![terminal(owner, 3)]);
}

#[test]
fn no_column_in_the_schema_holds_a_time() {
    let (_dir, store) = open();
    let mut tables = store
        .db
        .conn()
        .prepare("SELECT name FROM sqlite_schema WHERE type = 'table'")
        .unwrap();
    let tables: Vec<String> = tables
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(!tables.is_empty());
    let timed = ["usage", "cleanups"];
    for table in timed {
        assert!(tables.iter().any(|name| name == table), "{table}");
    }
    for table in tables
        .into_iter()
        .filter(|table| !timed.contains(&table.as_str()))
    {
        let mut columns = store
            .db
            .conn()
            .prepare(&format!(
                "SELECT name, type FROM pragma_table_info('{table}')"
            ))
            .unwrap();
        let columns: Vec<(String, String)> = columns
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for (name, kind) in columns {
            let name = name.to_lowercase();
            let kind = kind.to_lowercase();
            assert!(
                !["at", "ts"].contains(&name.as_str()),
                "{table}.{name} looks like a time"
            );
            for word in ["time", "date", "_at", "created", "updated", "clock"] {
                assert!(!name.contains(word), "{table}.{name} looks like a time");
                assert!(!kind.contains(word), "{table}.{name} is typed {kind}");
            }
        }
    }
}

/// Review focus 3, checked in the queries themselves: every `ORDER BY` in `mod.rs` (P1's
/// queries) orders by a version. The factory table's queries are in `factory.rs`; see
/// `the_factory_queries_order_only_by_a_generation_a_version_or_an_owner`. The one exception
/// is the `usage` table: this machine's own utilisation, not records, never synced, and read
/// by the minute it was recorded (`crate::usage`).
#[test]
fn every_query_that_orders_orders_by_version() {
    let source = include_str!("mod.rs").to_uppercase();
    let mut found = 0;
    for (at, _) in source.match_indices("ORDER BY") {
        found += 1;
        let rest = source[at + "ORDER BY".len()..].trim_start();
        let table = source[..at]
            .rsplit("FROM ")
            .next()
            .and_then(|query| query.split_whitespace().next());
        if table == Some("USAGE") {
            assert!(
                rest.starts_with("AT"),
                "usage orders by {}",
                &rest[..rest.len().min(40)]
            );
            continue;
        }
        assert!(
            rest.starts_with("VERSION"),
            "orders by {}",
            &rest[..rest.len().min(40)]
        );
    }
    assert!(found > 0, "since() orders its result");
}

#[test]
fn store_opens_with_full_sync_and_temp_tables_in_memory() {
    let (_dir, store) = open();
    // FULL, not NORMAL: in the write-ahead log a power cut under NORMAL could lose this
    // machine's last own versions, which peers may already hold.
    let sync_mode: i64 = store
        .db
        .conn()
        .pragma_query_value(None, "synchronous", |row| row.get(0))
        .unwrap();
    let temp_store: i64 = store
        .db
        .conn()
        .pragma_query_value(None, "temp_store", |row| row.get(0))
        .unwrap();
    let fullfsync: i64 = store
        .db
        .conn()
        .pragma_query_value(None, "fullfsync", |row| row.get(0))
        .unwrap();
    assert_eq!(sync_mode, 2); // FULL
    assert_eq!(temp_store, 2); // MEMORY
    assert_eq!(fullfsync, 1);
}

#[test]
fn settings_seq_tracks_applied_settings_without_reading_full_body() {
    let (_dir, mut store) = open();
    assert_eq!(store.settings_seq().unwrap(), 0);
    assert!(store.apply_settings(settings(4)).unwrap());
    assert_eq!(store.settings_seq().unwrap(), 4);
    assert!(!store.apply_settings(settings(2)).unwrap());
    assert_eq!(store.settings_seq().unwrap(), 4);
}

#[test]
fn settings_since_gives_the_settings_only_when_their_seq_is_not_the_one_seen() {
    let (_dir, mut store) = open();
    assert_eq!(store.settings_since(None).unwrap().map(|s| s.seq), Some(0));
    assert_eq!(store.settings_since(Some(0)).unwrap(), None);
    assert!(store.apply_settings(settings(4)).unwrap());
    assert_eq!(store.settings_since(Some(0)).unwrap(), Some(settings(4)));
    assert_eq!(store.settings_since(Some(4)).unwrap(), None);
}

#[test]
fn live_session_count_counts_only_live_sessions_of_that_owner() {
    let (_dir, mut store) = open();
    let me = MachineId::random();
    let peer = MachineId::random();
    let make_session =
        |id: u128, owner: MachineId, version: u64, state: SessionState, del: bool| {
            AnyRecord::Session(Record {
                owner,
                version,
                deleted: del,
                body: Session {
                    id: SessionId(uuid::Uuid::from_u128(id)),
                    workspace: WorkspaceId(uuid::Uuid::from_u128(1)),
                    terminal: TerminalId(uuid::Uuid::from_u128(3)),
                    model: "opus".into(),
                    state,
                    ..Session::fixture()
                },
            })
        };
    store.apply(&workspace(me, 1), me).unwrap();
    store.apply(&terminal(me, 2), me).unwrap();
    store.apply(&sample(me, 3), me).unwrap();
    for (idx, state) in [
        SessionState::Starting,
        SessionState::Working,
        SessionState::WaitingForYou,
        SessionState::Idle,
        SessionState::Stuck,
        SessionState::Finished,
        SessionState::Failed,
    ]
    .into_iter()
    .enumerate()
    {
        store
            .apply(
                &make_session(100 + idx as u128, me, 10 + idx as u64, state, false),
                me,
            )
            .unwrap();
    }
    store
        .apply(&make_session(200, me, 20, SessionState::Working, true), me)
        .unwrap();
    store
        .apply(
            &make_session(201, peer, 1, SessionState::Working, false),
            peer,
        )
        .unwrap();
    // Unreadable row of another kind does not affect live_session_count.
    insert_unreadable(&store, me, 30, "printer", "{}");

    assert_eq!(store.live_session_count(me).unwrap(), 5);
    assert_eq!(store.live_session_count(peer).unwrap(), 1);
    assert_eq!(store.live_session_count(MachineId::random()).unwrap(), 0);
}

/// One owner's sessions are read without its other records: a session row this build cannot
/// read is left out, and a row of another kind it cannot read is never parsed.
#[test]
fn sessions_of_gives_one_owners_sessions_not_deleted_and_leaves_out_a_row_it_cannot_read() {
    let (_dir, mut store) = open();
    let me = MachineId::random();
    let peer = MachineId::random();
    let numbered = |id: u128, owner: MachineId, version: u64| {
        let AnyRecord::Session(mut r) = session(owner, version) else {
            unreachable!()
        };
        r.body.id = SessionId(uuid::Uuid::from_u128(id));
        r
    };
    assert!(store.sessions_of(me).unwrap().is_empty());

    let first = numbered(40, me, 1);
    let mut gone = numbered(41, me, 2);
    gone.deleted = true;
    let mut failed = numbered(42, me, 3);
    failed.body.state = SessionState::Failed;
    for r in [&first, &gone, &failed] {
        store.apply(&AnyRecord::Session(r.clone()), me).unwrap();
    }
    store
        .apply(&AnyRecord::Session(numbered(43, peer, 1)), peer)
        .unwrap();
    store.apply(&terminal(me, 4), me).unwrap();
    insert_unreadable(
        &store,
        me,
        5,
        "session",
        r#"{"state":"from-a-newer-build"}"#,
    );
    insert_unreadable(&store, me, 6, "printer", "{}");

    assert_eq!(store.sessions_of(me).unwrap(), vec![first, failed]);
}

mod sessions_and_deleted {
    use super::*;

    #[test]
    fn a_deleted_session_of_the_owner_is_read_only_by_the_read_that_asks_for_it() {
        let (_dir, mut store) = open();
        let (me, peer) = (MachineId::random(), MachineId::random());
        let mut gone = session_at(me, 1, 40, 60, 70);
        gone.deleted = true;
        let kept = session_at(me, 2, 41, 61, 71);
        let mut theirs = session_at(peer, 1, 42, 62, 72);
        theirs.deleted = true;
        for (record, owner) in [(&gone, me), (&kept, me), (&theirs, peer)] {
            store
                .apply(&AnyRecord::Session(record.clone()), owner)
                .unwrap();
        }
        insert_unreadable(
            &store,
            me,
            3,
            "session",
            r#"{"state":"from-a-newer-build"}"#,
        );

        assert_eq!(store.sessions_of(me).unwrap(), vec![kept.clone()]);
        assert_eq!(store.sessions_and_deleted_of(me).unwrap(), [gone, kept]);
    }

    #[test]
    fn a_session_row_of_the_owner_this_build_cannot_read_is_named() {
        let (_dir, mut store) = open();
        let (me, peer) = (MachineId::random(), MachineId::random());
        let kept = session_at(me, 1, 40, 60, 70);
        let spoiled = session_at(me, 2, 41, 61, 71);
        let theirs = session_at(peer, 1, 42, 62, 72);
        for (record, owner) in [(&kept, me), (&spoiled, me), (&theirs, peer)] {
            store
                .apply(&AnyRecord::Session(record.clone()), owner)
                .unwrap();
        }
        let changed = store
            .db
            .conn()
            .execute(
                "UPDATE records SET record = json_set(record, '$.body.state', 'a-newer-builds') \
                 WHERE id != ?1",
                [kept.body.id.to_string()],
            )
            .unwrap();
        assert_eq!(changed, 2);
        insert_unreadable(&store, me, 3, "session", "{}");

        let (sessions, unreadable) = store.sessions_and_unreadable_of(me).unwrap();

        assert_eq!(sessions, [kept]);
        assert_eq!(unreadable, [spoiled.body.id]);
    }
}

/// A session record of `owner` with its id, workspace and terminal numbered.
fn session_at(
    owner: MachineId,
    version: u64,
    id: u128,
    workspace: u128,
    terminal: u128,
) -> Record<Session> {
    let AnyRecord::Session(mut record) = session(owner, version) else {
        unreachable!("`session` gives a session record");
    };
    record.body.id = SessionId(uuid::Uuid::from_u128(id));
    record.body.workspace = WorkspaceId(uuid::Uuid::from_u128(workspace));
    record.body.terminal = TerminalId(uuid::Uuid::from_u128(terminal));
    record
}

/// The three session reads find a session another machine wrote once sync has applied it here,
/// with that machine as its owner, and answer none for an id no record here names.
#[test]
fn each_session_read_finds_a_session_another_machine_wrote_after_a_sync_and_none_for_an_unknown_id()
{
    let (_dir, mut store) = open();
    let (me, peer) = (MachineId::random(), MachineId::random());
    let mine = session_at(me, 1, 50, 60, 70);
    store.apply(&AnyRecord::Session(mine.clone()), me).unwrap();
    let theirs = session_at(peer, 7, 51, 61, 71);
    // What a sync link does with a batch of the peer's records.
    store
        .apply_batch(
            &[AnyRecord::Session(theirs.clone()), terminal(peer, 8)],
            peer,
            |r| panic!("{r:?} is the peer's"),
        )
        .unwrap();

    let found = store.session(theirs.body.id).unwrap().unwrap();
    assert_eq!(found, theirs);
    assert_eq!(found.owner, peer);
    let found = store.session_on(theirs.body.terminal).unwrap().unwrap();
    assert_eq!((found.owner, &found), (peer, &theirs));
    let found = store.session_in(theirs.body.workspace).unwrap().unwrap();
    assert_eq!((found.owner, &found), (peer, &theirs));
    assert_eq!(store.session(mine.body.id).unwrap(), Some(mine.clone()));
    assert_eq!(
        store.session_on(mine.body.terminal).unwrap(),
        Some(mine.clone())
    );
    assert_eq!(store.session_in(mine.body.workspace).unwrap(), Some(mine));

    let unknown = uuid::Uuid::from_u128(99);
    assert_eq!(store.session(SessionId(unknown)).unwrap(), None);
    assert_eq!(store.session_on(TerminalId(unknown)).unwrap(), None);
    assert_eq!(store.session_in(WorkspaceId(unknown)).unwrap(), None);
}

/// Each session read gives a deleted record too, as `workspace` and `terminal` do, so a caller
/// tells a gone session from one no record names. Only session rows answer: a workspace or a
/// terminal under the same id, or a terminal in the same workspace, is another record.
#[test]
fn each_session_read_gives_a_deleted_session_and_reads_only_session_rows() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    // The other kinds go in first, so a read that ignored the kind would find them first.
    let mut same_id = workspace(owner, 1);
    if let AnyRecord::Workspace(r) = &mut same_id {
        r.body.id = WorkspaceId(uuid::Uuid::from_u128(50));
    }
    store.apply(&same_id, owner).unwrap();
    let mut in_workspace = terminal(owner, 2);
    if let AnyRecord::Terminal(r) = &mut in_workspace {
        r.body.id = TerminalId(uuid::Uuid::from_u128(70));
        r.body.workspace = WorkspaceId(uuid::Uuid::from_u128(60));
    }
    store.apply(&in_workspace, owner).unwrap();
    assert_eq!(
        store.session(SessionId(uuid::Uuid::from_u128(50))).unwrap(),
        None
    );
    assert_eq!(
        store
            .session_in(WorkspaceId(uuid::Uuid::from_u128(60)))
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .session_on(TerminalId(uuid::Uuid::from_u128(70)))
            .unwrap(),
        None
    );

    let mut gone = session_at(owner, 3, 50, 60, 70);
    gone.deleted = true;
    store
        .apply(&AnyRecord::Session(gone.clone()), owner)
        .unwrap();
    assert_eq!(store.session(gone.body.id).unwrap(), Some(gone.clone()));
    assert_eq!(
        store.session_on(gone.body.terminal).unwrap(),
        Some(gone.clone())
    );
    assert_eq!(store.session_in(gone.body.workspace).unwrap(), Some(gone));
}

/// A workspace may have had several sessions, as a start after an end makes: `session_in` gives
/// the one with the highest version, whatever their ids or their order of arrival. Should two
/// sessions name one terminal, `session_on` gives the newer too.
#[test]
fn session_in_and_session_on_give_the_session_with_the_highest_version() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let older = session_at(owner, 2, 90, 60, 70);
    let newer = session_at(owner, 5, 10, 60, 70);
    let elsewhere = session_at(owner, 9, 11, 61, 72);
    for record in [&newer, &elsewhere, &older] {
        store
            .apply(&AnyRecord::Session(record.clone()), owner)
            .unwrap();
    }
    assert_eq!(
        store.session_in(newer.body.workspace).unwrap(),
        Some(newer.clone())
    );
    assert_eq!(store.session_on(older.body.terminal).unwrap(), Some(newer));
    assert_eq!(
        store.session_on(elsewhere.body.terminal).unwrap(),
        Some(elsewhere)
    );
}

/// A session row this build cannot read, one a newer build left before a rollback, is left out
/// with a warning, as `sessions_of` leaves it out: the session reads answer the routes that
/// used `sessions_of`, and their answers stay as they were. A readable session of the same
/// workspace still answers.
#[test]
fn each_session_read_leaves_out_a_session_row_it_cannot_read() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let readable = session_at(owner, 1, 50, 60, 70);
    store
        .apply(&AnyRecord::Session(readable.clone()), owner)
        .unwrap();
    let (id, workspace, terminal) = (
        uuid::Uuid::from_u128(51),
        uuid::Uuid::from_u128(60),
        uuid::Uuid::from_u128(71),
    );
    store
        .db
        .conn()
        .execute(
            "INSERT INTO records (kind, id, owner, version, record) VALUES ('session', ?1, ?2, 2, ?3)",
            params![
                id.to_string(),
                owner.to_string(),
                format!(
                    r#"{{"kind":"session","owner":"{owner}","version":2,"deleted":false,"body":{{"id":"{id}","workspace":"{workspace}","terminal":"{terminal}","model":"m","state":"from-a-newer-build"}}}}"#
                )
            ],
        )
        .unwrap();
    assert_eq!(store.session(SessionId(id)).unwrap(), None);
    assert_eq!(store.session_on(TerminalId(terminal)).unwrap(), None);
    assert_eq!(
        store.session_in(WorkspaceId(workspace)).unwrap(),
        Some(readable)
    );
}

/// The plan SQLite makes for `sql`, one line per step.
fn plan(store: &Store, sql: &str) -> Vec<String> {
    let mut query = store
        .db
        .conn()
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap();
    let count = query.parameter_count();
    let params: Vec<String> = (0..count).map(|_| String::new()).collect();
    query
        .query_map(rusqlite::params_from_iter(params), |row| {
            row.get::<_, String>(3)
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Each session read is answered from an index, not by reading every owner's sessions: SQLite
/// searches `records` through the index named and never scans it or sorts in a temporary tree.
#[test]
fn each_session_read_searches_an_index_and_reads_no_other_session() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    for n in 0..50 {
        let record = session_at(
            owner,
            n + 1,
            1000 + u128::from(n),
            2000,
            3000 + u128::from(n),
        );
        store.apply(&AnyRecord::Session(record), owner).unwrap();
    }
    assert_each_session_read_searches_its_index(&store);
}

/// SQLite answers each session read by searching `records` through the index named, and never
/// scans it or sorts in a temporary tree.
fn assert_each_session_read_searches_its_index(store: &Store) {
    for (sql, index) in [
        (SESSION_BY_ID, "sqlite_autoindex_records_1"),
        (SESSION_ON_TERMINAL, "records_session_by_terminal"),
        (SESSION_IN_WORKSPACE, "records_session_by_workspace"),
    ] {
        let steps = plan(store, sql);
        assert!(
            steps
                .iter()
                .any(|step| step.starts_with("SEARCH records USING INDEX ")
                    && step.contains(index)),
            "{sql}: {steps:?}"
        );
        for step in &steps {
            assert!(!step.starts_with("SCAN"), "{sql}: {steps:?}");
            assert!(!step.contains("TEMP B-TREE"), "{sql}: {steps:?}");
        }
    }
}

/// A file at step 2 that already holds session rows (this machine's, a peer's, a deleted one
/// and one this build cannot read) opens at the current schema. Step 3 indexes the rows it
/// finds, so each session read finds every row written before it through its index, leaves
/// out the unreadable one, and finds a session written after it too.
#[test]
fn step_3_indexes_the_session_rows_a_step_2_file_already_holds() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("foundry.db");
    let (me, peer) = (MachineId::random(), MachineId::random());
    let mine = session_at(me, 1, 50, 60, 70);
    let theirs = session_at(peer, 4, 51, 61, 71);
    let mut gone = session_at(me, 2, 52, 62, 72);
    gone.deleted = true;
    let (unreadable, its_workspace, its_terminal) = (
        uuid::Uuid::from_u128(53),
        uuid::Uuid::from_u128(63),
        uuid::Uuid::from_u128(73),
    );
    {
        let mut conn = rusqlite::Connection::open(&path).unwrap();
        migrate(&mut conn, 2).unwrap();
        let tx = conn.transaction().unwrap();
        for (record, owner) in [(&mine, me), (&theirs, peer), (&gone, me)] {
            let applied = apply_in_tx(&tx, &AnyRecord::Session(record.clone()), owner).unwrap();
            assert_eq!(applied, Applied::Stored);
        }
        tx.execute(
            "INSERT INTO records (kind, id, owner, version, record) VALUES ('session', ?1, ?2, 3, ?3)",
            params![
                unreadable.to_string(),
                me.to_string(),
                format!(
                    r#"{{"kind":"session","owner":"{me}","version":3,"deleted":false,"body":{{"id":"{unreadable}","workspace":"{its_workspace}","terminal":"{its_terminal}","model":"m","state":"from-a-newer-build"}}}}"#
                )
            ],
        )
        .unwrap();
        tx.commit().unwrap();
        assert_eq!(user_version(&conn).unwrap(), 2);
    }

    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len());
    assert_each_session_read_searches_its_index(&store);
    for record in [&mine, &theirs, &gone] {
        assert_eq!(
            store.session(record.body.id).unwrap().as_ref(),
            Some(record)
        );
        assert_eq!(
            store.session_on(record.body.terminal).unwrap().as_ref(),
            Some(record)
        );
        assert_eq!(
            store.session_in(record.body.workspace).unwrap().as_ref(),
            Some(record)
        );
    }
    assert_eq!(store.session(SessionId(unreadable)).unwrap(), None);
    assert_eq!(store.session_on(TerminalId(its_terminal)).unwrap(), None);
    assert_eq!(store.session_in(WorkspaceId(its_workspace)).unwrap(), None);

    let later = session_at(me, 5, 54, 64, 74);
    store.apply(&AnyRecord::Session(later.clone()), me).unwrap();
    assert_eq!(store.session(later.body.id).unwrap().as_ref(), Some(&later));
    assert_eq!(
        store.session_on(later.body.terminal).unwrap().as_ref(),
        Some(&later)
    );
    assert_eq!(store.session_in(later.body.workspace).unwrap(), Some(later));
}

#[test]
fn apply_batch_stores_valid_prefix_skips_stale_and_reports_not_owner() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let other = MachineId::random();

    // Seed workspace at version 2 so version 1 is stale.
    store.apply(&workspace(owner, 2), owner).unwrap();

    let mut refused = Vec::new();
    let batch = [
        workspace(owner, 1),      // stale
        terminal(other, 1),       // not owner
        terminal(owner, 3),       // stored
        session(owner, u64::MAX), // error mid-batch
        sample(owner, 4),         // must not be stored after error
    ];
    let err = store
        .apply_batch(&batch, owner, |r| refused.push(r.owner()))
        .unwrap_err();
    assert!(matches!(err, StoreError::TooLarge { .. }), "{err}");
    assert_eq!(refused, vec![other]);
    assert_eq!(
        store.since(owner, 0).unwrap(),
        vec![workspace(owner, 2), terminal(owner, 3)]
    );
}

// Factory records.

fn run_id(repo: &str, issue: u64, attempt: u32) -> RunId {
    RunId::new(repo, issue, attempt).unwrap()
}

fn fr(owner: MachineId, version: u64, body: FactoryBody) -> FactoryRecord {
    FactoryRecord {
        owner,
        version,
        body,
    }
}

/// A run event whose `ts` and `ms` are given, so a test can make the times disagree with the
/// versions.
fn run_event(
    owner: MachineId,
    version: u64,
    run: &RunId,
    generation: u64,
    ms: u64,
) -> FactoryRecord {
    fr(
        owner,
        version,
        FactoryBody::RunEvent(RunEvent {
            run: run.clone(),
            generation,
            ts: format!("2026-10-04T10:00:{:02}.000Z", ms % 60),
            ms,
            event: "step_changed".into(),
            data: serde_json::json!({"step": "red"}),
            cause: None,
        }),
    )
}

fn status_body(project: ProjectId, pass: u64, generation: u64) -> FactoryStatus {
    FactoryStatus {
        project,
        pass,
        holds: true,
        generation,
        not_holding: None,
        idle: None,
        owner_ignored: false,
        ready: vec![],
        feedback_waiting: vec![],
        runs: vec![],
        held_up: vec![],
        gate_infra: vec![],
        finished: vec![],
        foreign: vec![],
        to_remove: vec![],
        credential: None,
        pool: None,
        typical_minutes: None,
        typical_build_minutes: None,
        typical_ready_minutes: None,
        unreadable: vec![],
        gate_infra_detail: vec![],
        director_token_missing: vec![],
        app_to_install: None,
        runs_unlisted: false,
        config_missing: false,
        app_lacks_actions: false,
        queue: None,
    }
}

fn status(
    owner: MachineId,
    version: u64,
    project: ProjectId,
    pass: u64,
    generation: u64,
) -> FactoryRecord {
    fr(
        owner,
        version,
        FactoryBody::Status(status_body(project, pass, generation)),
    )
}

fn held_body(logins: &[&str]) -> MachineHeld {
    MachineHeld {
        logins: logins.iter().map(|l| (*l).to_owned()).collect(),
        skill: true,
        ..Default::default()
    }
}

fn held(owner: MachineId, version: u64, logins: &[&str]) -> FactoryRecord {
    fr(owner, version, FactoryBody::Held(held_body(logins)))
}

fn turn_body(session: SessionId, turn: u64) -> SessionTurn {
    SessionTurn {
        session,
        workspace: WorkspaceId(uuid::Uuid::from_u128(1)),
        project: ProjectId(uuid::Uuid::from_u128(2)),
        turn,
        prompts: turn,
        question: false,
    }
}

fn turn_record(owner: MachineId, version: u64, session: SessionId, turn: u64) -> FactoryRecord {
    fr(owner, version, FactoryBody::Turn(turn_body(session, turn)))
}

/// P1's record of `id`, owned by `owner`: the machine whose `session_turn` is the session's.
fn session_named(owner: MachineId, version: u64, id: SessionId) -> AnyRecord {
    let AnyRecord::Session(mut record) = session(owner, version) else {
        unreachable!("`session` gives a session record");
    };
    record.body.id = id;
    AnyRecord::Session(record)
}

/// Stores P1's record of a new session owned by `owner`, and gives its id.
fn owned_session(store: &mut Store, owner: MachineId) -> SessionId {
    let id = SessionId::random();
    assert_eq!(
        store.apply(&session_named(owner, 1, id), owner).unwrap(),
        Applied::Stored
    );
    id
}

fn every_factory_kind(owner: MachineId, version: u64) -> Vec<FactoryRecord> {
    vec![
        run_event(owner, version, &run_id("a/b", 1, 1), 1, 5),
        status(owner, version, ProjectId(uuid::Uuid::from_u128(2)), 1, 1),
        held(owner, version, &["tomkaczocha"]),
        turn_record(owner, version, SessionId(uuid::Uuid::from_u128(4)), 1),
    ]
}

fn factory_rows(store: &Store) -> i64 {
    store
        .db
        .conn()
        .query_row("SELECT COUNT(*) FROM factory_records", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn apply_factory_stores_every_kind_from_its_owner() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    for record in every_factory_kind(owner, 1) {
        assert_eq!(
            store.apply_factory(&record, owner).unwrap(),
            Applied::Stored,
            "{record:?}"
        );
    }
    assert_eq!(factory_rows(&store), 4);
    assert_eq!(
        store.factory_since(owner, 0, usize::MAX).unwrap(),
        every_factory_kind(owner, 1)
    );
}

#[test]
fn apply_factory_refuses_a_record_from_a_machine_that_is_not_its_owner() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let other = MachineId::random();
    for record in every_factory_kind(owner, 1) {
        assert_eq!(
            store.apply_factory(&record, other).unwrap(),
            Applied::NotOwner
        );
    }
    assert_eq!(factory_rows(&store), 0);
}

/// A machine that does not own a session writes its turn under a key of its own, so its turn
/// never stops the owner's from being applied, whichever arrives first, and every replica reads
/// the owner's turn.
#[test]
fn a_turn_from_a_machine_that_does_not_own_the_session_never_stops_the_owners_turns() {
    let owner = MachineId::random();
    let other = MachineId::random();
    let session = SessionId::random();
    let p1 = session_named(owner, 1, session);
    let honest = [
        turn_record(owner, 1, session, 1),
        turn_record(owner, 2, session, 2),
    ];
    let claim = turn_record(other, 9, session, 7);

    let (_first_dir, mut claim_first) = open();
    let (_last_dir, mut claim_last) = open();
    assert_eq!(claim_first.apply(&p1, owner).unwrap(), Applied::Stored);
    assert_eq!(
        claim_first.apply_factory(&claim, other).unwrap(),
        Applied::Stored
    );
    for turn in &honest {
        assert_eq!(
            claim_first.apply_factory(turn, owner).unwrap(),
            Applied::Stored
        );
    }
    for turn in &honest {
        assert_eq!(
            claim_last.apply_factory(turn, owner).unwrap(),
            Applied::Stored
        );
    }
    assert_eq!(
        claim_last.apply_factory(&claim, other).unwrap(),
        Applied::Stored
    );
    assert_eq!(claim_last.apply(&p1, owner).unwrap(), Applied::Stored);

    for store in [&claim_first, &claim_last] {
        assert_eq!(
            store.session_turn(session).unwrap(),
            Some(turn_body(session, 2))
        );
        assert_eq!(factory_rows(store), 2);
        assert_eq!(
            store.factory_since(other, 0, 10).unwrap(),
            vec![claim.clone()]
        );
    }
}

/// A session's turn and P1's session record sync apart: an honest turn that arrives first is
/// applied, and read as the session's turn once the record says whose session it is.
#[test]
fn a_turn_that_arrives_before_its_session_record_is_applied_and_read_once_the_record_arrives() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let session = SessionId::random();
    assert_eq!(
        store
            .apply_factory(&turn_record(owner, 1, session, 3), owner)
            .unwrap(),
        Applied::Stored
    );
    assert_eq!(store.session_turn(session).unwrap(), None);
    assert_eq!(
        store
            .apply(&session_named(owner, 1, session), owner)
            .unwrap(),
        Applied::Stored
    );
    assert_eq!(
        store.session_turn(session).unwrap(),
        Some(turn_body(session, 3))
    );
}

/// Only the owner's turn is the session's: another machine's turn for it never reads as one.
#[test]
fn a_session_whose_owner_has_written_no_turn_has_none() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let other = MachineId::random();
    let session = owned_session(&mut store, owner);
    assert_eq!(
        store
            .apply_factory(&turn_record(other, 1, session, 4), other)
            .unwrap(),
        Applied::Stored
    );
    assert_eq!(store.session_turn(session).unwrap(), None);
}

/// Every factory key holds its writer, so `apply_factory` never meets another owner's row
/// under a record's key; should a key ever lose its writer, the row held still wins. The row is
/// put in by hand, as no key `apply_factory` writes can collide.
#[test]
fn apply_factory_refuses_a_key_another_owner_holds() {
    let (_dir, mut store) = open();
    let holder = MachineId::random();
    let sender = MachineId::random();
    let session = SessionId::random();
    let held_row = turn_record(holder, 1, session, 1);
    let claim = turn_record(sender, 9, session, 2);
    let key = claim.key();
    store
        .db
        .conn()
        .execute(
            "INSERT INTO factory_records (kind, id, owner, version, record)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                key.kind,
                key.id,
                holder.to_string(),
                1_i64,
                serde_json::to_string(&held_row).unwrap()
            ],
        )
        .unwrap();
    assert_eq!(
        store.apply_factory(&claim, sender).unwrap(),
        Applied::NotOwner
    );
    assert_eq!(factory_rows(&store), 1);
    assert!(store.factory_since(sender, 0, 10).unwrap().is_empty());
    assert_eq!(store.factory_since(holder, 0, 10).unwrap(), vec![held_row]);
}

#[test]
fn apply_factory_batch_refuses_a_key_another_owner_holds() {
    let (_dir, mut store) = open();
    let holder = MachineId::random();
    let sender = MachineId::random();
    let session = SessionId::random();
    let held_row = turn_record(holder, 1, session, 1);
    let claim = turn_record(sender, 9, session, 2);
    let key = claim.key();
    store
        .db
        .conn()
        .execute(
            "INSERT INTO factory_records (kind, id, owner, version, record)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                key.kind,
                key.id,
                holder.to_string(),
                1_i64,
                serde_json::to_string(&held_row).unwrap()
            ],
        )
        .unwrap();
    let mut stored = Vec::new();
    let mut refused = Vec::new();
    store
        .apply_factory_batch(
            std::slice::from_ref(&claim),
            sender,
            |record| stored.push(record.version),
            |record| refused.push(record.version),
        )
        .unwrap();
    assert!(stored.is_empty());
    assert_eq!(refused, vec![9]);
    assert_eq!(factory_rows(&store), 1);
    assert!(store.factory_since(sender, 0, 10).unwrap().is_empty());
    assert_eq!(store.factory_since(holder, 0, 10).unwrap(), vec![held_row]);
}

#[test]
fn apply_factory_takes_only_a_higher_version() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let project = ProjectId::random();
    let session = owned_session(&mut store, owner);
    let status_at = |version, pass| status(owner, version, project, pass, 1);
    let turn_at = |version, turn| turn_record(owner, version, session, turn);

    assert_eq!(
        store.apply_factory(&status_at(5, 10), owner).unwrap(),
        Applied::Stored
    );
    assert_eq!(
        store.apply_factory(&turn_at(6, 1), owner).unwrap(),
        Applied::Stored
    );
    for version in [5, 4, 1] {
        assert_eq!(
            store.apply_factory(&status_at(version, 99), owner).unwrap(),
            Applied::Stale
        );
        assert_eq!(
            store
                .apply_factory(&turn_at(version + 1, 99), owner)
                .unwrap(),
            Applied::Stale
        );
    }
    assert_eq!(store.statuses(project).unwrap()[0].1.pass, 10);
    assert_eq!(store.session_turn(session).unwrap().unwrap().turn, 1);

    assert_eq!(
        store.apply_factory(&status_at(6, 11), owner).unwrap(),
        Applied::Stored
    );
    assert_eq!(
        store.apply_factory(&turn_at(7, 2), owner).unwrap(),
        Applied::Stored
    );
    assert_eq!(store.statuses(project).unwrap()[0].1.pass, 11);
    assert_eq!(store.session_turn(session).unwrap().unwrap().turn, 2);
    assert_eq!(factory_rows(&store), 2);
}

#[test]
fn applying_a_factory_record_twice_changes_nothing() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    for record in every_factory_kind(owner, 3) {
        assert_eq!(
            store.apply_factory(&record, owner).unwrap(),
            Applied::Stored
        );
        assert_eq!(store.apply_factory(&record, owner).unwrap(), Applied::Stale);
    }
    assert_eq!(factory_rows(&store), 4);
    assert_eq!(
        store.factory_since(owner, 0, usize::MAX).unwrap(),
        every_factory_kind(owner, 3)
    );
}

#[test]
fn apply_factory_refuses_a_version_above_what_the_store_can_hold() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let record = held(owner, 1u64 << 63, &["a"]);
    assert!(matches!(
        store.apply_factory(&record, owner),
        Err(StoreError::TooLarge { .. })
    ));
    assert_eq!(factory_rows(&store), 0);
}

#[test]
fn own_next_factory_version_rises_and_survives_a_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("foundry.db");
    let mut store = Store::open(&path).unwrap();
    let first = store.own_next_factory_version().unwrap();
    let second = store.own_next_factory_version().unwrap();
    assert!(second > first);
    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert!(store.own_next_factory_version().unwrap() > second);
}

#[test]
fn the_factory_version_and_the_p1_version_count_apart() {
    let (_dir, mut store) = open();
    let p1: Vec<u64> = (0..3).map(|_| store.own_next_version().unwrap()).collect();
    assert_eq!(p1, [1, 2, 3]);
    let first = store.own_next_factory_version().unwrap();
    assert_eq!(store.own_next_factory_version().unwrap(), first + 1);
    // The factory counter did not move P1's.
    assert_eq!(store.own_next_version().unwrap(), 4);
    let next = store.own_next_factory_version().unwrap();
    assert_eq!(next, first + 2);
}

#[test]
fn factory_since_gives_one_owners_records_above_a_version_lowest_first_up_to_a_limit() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let other = MachineId::random();
    for version in [4, 2, 5, 3, 1] {
        let record = held(owner, version, &["x"]);
        store.apply_factory(&record, owner).unwrap();
    }
    let project = ProjectId::random();
    store
        .apply_factory(&status(other, 2, project, 1, 1), other)
        .unwrap();
    // One key per owner for `held`, so only the last stored version of it remains.
    assert_eq!(
        store.factory_since(owner, 0, 10).unwrap(),
        vec![held(owner, 5, &["x"])]
    );
    assert!(
        store
            .factory_since(owner, u64::MAX, 100)
            .unwrap()
            .is_empty()
    );

    let run = run_id("a/b", 1, 1);
    for version in [10, 8, 9, 7] {
        let record = run_event(owner, version, &run, 1, 1);
        store.apply_factory(&record, owner).unwrap();
    }
    let versions =
        |records: Vec<FactoryRecord>| -> Vec<u64> { records.iter().map(|r| r.version).collect() };
    assert_eq!(
        versions(store.factory_since(owner, 0, 100).unwrap()),
        [5, 7, 8, 9, 10]
    );
    assert_eq!(
        versions(store.factory_since(owner, 7, 100).unwrap()),
        [8, 9, 10]
    );
    assert_eq!(versions(store.factory_since(owner, 0, 2).unwrap()), [5, 7]);
    assert_eq!(versions(store.factory_since(other, 0, 100).unwrap()), [2]);
    assert!(store.factory_since(owner, 10, 100).unwrap().is_empty());
}

#[test]
fn factory_since_fails_on_a_row_of_a_kind_it_does_not_know() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    store.apply_factory(&held(owner, 1, &["a"]), owner).unwrap();
    store
        .db
        .conn()
        .execute(
            "INSERT INTO factory_records (kind, id, owner, version, record)
             VALUES ('mystery', 'x', ?1, 2, ?2)",
            params![
                owner.to_string(),
                format!(r#"{{"owner":"{owner}","version":2,"kind":"mystery","body":{{}}}}"#)
            ],
        )
        .unwrap();
    assert!(matches!(
        store.factory_since(owner, 0, 10),
        Err(StoreError::Json(_))
    ));
    // A limit that stops before the row does not read it.
    assert_eq!(store.factory_since(owner, 0, 1).unwrap().len(), 1);
}

#[test]
fn factory_versions_gives_the_highest_per_owner_from_the_factory_table_only() {
    let (_dir, mut store) = open();
    let one = MachineId::random();
    let two = MachineId::random();
    let three = MachineId::random();
    assert!(store.factory_versions().unwrap().is_empty());
    store.apply(&workspace(three, 77), three).unwrap();
    store.apply_factory(&held(one, 3, &["a"]), one).unwrap();
    store
        .apply_factory(&run_event(one, 8, &run_id("a/b", 1, 1), 1, 1), one)
        .unwrap();
    store.apply_factory(&held(two, 2, &["a"]), two).unwrap();
    let versions = store.factory_versions().unwrap();
    assert_eq!(versions, BTreeMap::from([(one, 8), (two, 2)]));
    // And P1's `versions` does not show the factory owners.
    assert_eq!(store.versions().unwrap(), BTreeMap::from([(three, 77)]));
}

#[test]
fn p1_reads_never_return_or_count_a_factory_record() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let session_id = SessionId(uuid::Uuid::from_u128(4));
    store.apply(&session(owner, 1), owner).unwrap();
    let before_since = store.since(owner, 0).unwrap();
    let before_versions = store.versions().unwrap();
    let before_live = store.live_session_count(owner).unwrap();
    assert_eq!(before_live, 1);

    let factory_owner = MachineId::random();
    for record in every_factory_kind(owner, 50) {
        store.apply_factory(&record, owner).unwrap();
    }
    // A turn for the owner's session from a second machine is stored under a key of its own,
    // and never reads as the session's turn.
    assert_eq!(
        store
            .apply_factory(
                &turn_record(factory_owner, 60, session_id, 3),
                factory_owner,
            )
            .unwrap(),
        Applied::Stored
    );
    assert_eq!(
        store.session_turn(session_id).unwrap(),
        Some(turn_body(session_id, 1))
    );
    // And a record the second machine really owns, stored, is still no P1 record.
    assert_eq!(
        store
            .apply_factory(&held(factory_owner, 61, &["x"]), factory_owner)
            .unwrap(),
        Applied::Stored
    );
    assert_eq!(
        store
            .apply_factory(
                &turn_record(factory_owner, 62, SessionId(uuid::Uuid::from_u128(9)), 1),
                factory_owner,
            )
            .unwrap(),
        Applied::Stored
    );
    assert!(
        !store
            .factory_since(factory_owner, 0, 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.since(owner, 0).unwrap(), before_since);
    assert!(store.since(factory_owner, 0).unwrap().is_empty());
    assert_eq!(store.versions().unwrap(), before_versions);
    assert_eq!(store.live_session_count(owner).unwrap(), before_live);
    assert_eq!(store.live_session_count(factory_owner).unwrap(), 0);
    assert!(store.sessions_of(factory_owner).unwrap().is_empty());
}

#[test]
fn run_events_read_back_in_generation_order_whatever_the_versions_and_times() {
    let (_dir, mut store) = open();
    let first = MachineId::random();
    let second = MachineId::random();
    let run = run_id("a/b", 1, 1);
    // Generation 2 has the lower version and the earlier time.
    let late = run_event(first, 9, &run, 1, 9_000);
    let early = run_event(second, 1, &run, 2, 1_000);
    // Generation 10 has the lowest version of all and a misleading time.
    let tenth = run_event(first, 0, &run, 10, 500);
    store.apply_factory(&early, second).unwrap();
    store.apply_factory(&late, first).unwrap();
    store.apply_factory(&tenth, first).unwrap();
    let events = store.run_events(&run).unwrap();
    assert_eq!(events.len(), 3);
    assert_eq!(
        events.iter().map(|e| e.generation).collect::<Vec<_>>(),
        [1, 2, 10]
    );
    assert_eq!(events[0].ms, 9_000);
}

// Pins the read order should the query plan change: the primary-key range read yields
// `<run>/<owner>/<version>` in owner order by itself today.
#[test]
fn run_events_of_one_generation_and_version_come_back_in_owner_order() {
    let (_dir, mut store) = open();
    let run = run_id("a/b", 1, 1);
    let mut owners = [MachineId::random(), MachineId::random()];
    owners.sort_by_key(|o| o.to_string());
    let [low, high] = owners;
    // Applied in reverse owner order; the ms tells whose event is whose.
    store
        .apply_factory(&run_event(high, 5, &run, 3, 222), high)
        .unwrap();
    store
        .apply_factory(&run_event(low, 5, &run, 3, 111), low)
        .unwrap();
    let events = store.run_events(&run).unwrap();
    assert_eq!(events.iter().map(|e| e.ms).collect::<Vec<_>>(), [111, 222]);
}

#[test]
fn run_events_of_one_generation_come_back_in_version_order() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let run = run_id("a/b", 1, 1);
    // Applied out of order, with times that run the other way.
    for (version, ms) in [(3, 100), (1, 300), (2, 200)] {
        let record = run_event(owner, version, &run, 4, ms);
        assert_eq!(
            store.apply_factory(&record, owner).unwrap(),
            Applied::Stored
        );
    }
    let events = store.run_events(&run).unwrap();
    assert_eq!(
        events.iter().map(|e| e.ms).collect::<Vec<_>>(),
        [300, 200, 100]
    );
}

#[test]
fn run_events_hold_one_run_and_only_events() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let run = run_id("a/b", 1, 1);
    let longer = run_id("a/b", 1, 10);
    assert_eq!(longer.to_string(), format!("{run}0"));
    let mut version = 0;
    let put = |store: &mut Store, record: FactoryRecord| {
        store.apply_factory(&record, owner).unwrap();
    };
    for (run, generation) in [(&run, 1), (&longer, 1), (&run, 2)] {
        version += 1;
        put(&mut store, run_event(owner, version, run, generation, 1));
    }
    put(&mut store, held(owner, 10, &["a"]));
    put(&mut store, status(owner, 11, ProjectId::random(), 1, 1));
    let events = store.run_events(&run).unwrap();
    assert_eq!(events.len(), 2);
    assert!(events.iter().all(|e| e.run == run));
    let longer_events = store.run_events(&longer).unwrap();
    assert_eq!(longer_events.len(), 1);
    assert!(store.run_events(&run_id("a/b", 2, 1)).unwrap().is_empty());
}

#[test]
fn runs_of_gives_each_run_of_the_repo_once_in_order() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let other = MachineId::random();
    let mut version = 0;
    let mut put = |store: &mut Store, from: MachineId, run: &RunId, generation| {
        version += 1;
        store
            .apply_factory(&run_event(from, version, run, generation, 1), from)
            .unwrap();
    };
    let two = run_id("Rawphp/SoftFac", 2, 1);
    let ten = run_id("rawphp/softfac", 10, 1);
    put(&mut store, owner, &two, 1);
    put(&mut store, owner, &two, 1);
    put(&mut store, other, &two, 2);
    put(&mut store, owner, &ten, 1);
    put(&mut store, owner, &run_id("rawphp/softfac-extra", 3, 1), 1);
    put(&mut store, owner, &run_id("rawphp/soft", 4, 1), 1);
    put(&mut store, owner, &run_id("other/softfac", 5, 1), 1);
    let expected = vec![two.clone(), ten.clone()];
    assert_eq!(store.runs_of("rawphp/softfac").unwrap(), expected);
    assert_eq!(store.runs_of("RawPHP/SoftFac").unwrap(), expected);
    assert!(store.runs_of("rawphp/none").unwrap().is_empty());
}

#[test]
fn runs_of_keeps_out_a_repo_whose_name_extends_the_one_asked_for() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let mut version = 0;
    let mut put = |store: &mut Store, run: &RunId| {
        version += 1;
        store
            .apply_factory(&run_event(owner, version, run, 1, 1), owner)
            .unwrap();
    };
    let plain = run_id("rawphp/softfac", 8, 1);
    let own = run_id("rawphp/softfac__x", 1, 1);
    // Its key, `rawphp__softfac__8__1__3__1`, reads like a run of `rawphp/softfac`.
    let lookalike = run_id("rawphp/softfac__8__1", 3, 1);
    for run in [&plain, &own, &lookalike] {
        put(&mut store, run);
    }
    assert_eq!(store.runs_of("rawphp/softfac").unwrap(), vec![plain]);
    assert_eq!(store.runs_of("rawphp/softfac__x").unwrap(), vec![own]);
    assert_eq!(
        store.runs_of("rawphp/softfac__8__1").unwrap(),
        vec![lookalike]
    );
}

#[test]
fn runs_of_reads_the_run_from_the_key_and_never_parses_another_repos_records() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let run = run_id("rawphp/softfac", 2, 1);
    store
        .apply_factory(&run_event(owner, 1, &run, 1, 1), owner)
        .unwrap();
    store
        .db
        .conn()
        .execute(
            "INSERT INTO factory_records (kind, id, owner, version, record) \
             VALUES ('run_event', ?1, ?2, 2, 'not json')",
            params![format!("other__repo__1__1/{owner}/2"), owner.to_string()],
        )
        .unwrap();
    assert_eq!(store.runs_of("rawphp/softfac").unwrap(), vec![run]);
}

#[test]
fn runs_of_folds_the_repo_as_a_run_id_does() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let run = run_id("rawphp/softfack", 2, 1);
    store
        .apply_factory(&run_event(owner, 1, &run, 1, 1), owner)
        .unwrap();
    assert_eq!(store.runs_of("RawPHP/SoftFacK").unwrap(), vec![run]);
    // U+212A KELVIN SIGN lowercases to `k` in Unicode, but is no legal repo character.
    assert!(store.runs_of("rawphp/softfac\u{212A}").unwrap().is_empty());
    assert!(store.runs_of("not a repo").unwrap().is_empty());
}

mod runs_of_issue {
    use super::*;

    #[test]
    fn runs_of_issue_gives_each_run_of_that_issue_alone_once_in_attempt_order() {
        let (_dir, mut store) = open();
        let (owner, other) = (MachineId::random(), MachineId::random());
        let attempts = [1, 2, 10].map(|attempt| run_id("rawphp/softfac", 8, attempt));
        let inside_the_key_range = run_id("rawphp/softfac__8", 1, 1);
        let elsewhere = [
            run_id("rawphp/softfac", 80, 1),
            run_id("rawphp/softfac", 7, 1),
            run_id("rawphp/softfac", 88, 1),
            run_id("rawphp/softfac-extra", 8, 1),
            inside_the_key_range.clone(),
        ];
        let written = attempts
            .iter()
            .flat_map(|run| [(owner, run), (other, run)])
            .chain(elsewhere.iter().map(|run| (owner, run)));
        for (version, (from, run)) in (1..).zip(written) {
            store
                .apply_factory(&run_event(from, version, run, 1, 1), from)
                .unwrap();
        }

        assert_eq!(
            store.runs_of_issue("rawphp/softfac", 8.into()).unwrap(),
            attempts
        );
        assert_eq!(
            store.runs_of_issue("RawPHP/SoftFac", 8.into()).unwrap(),
            attempts
        );
        assert_eq!(store.runs_of_issue("not a repo", 8.into()).unwrap(), []);
        assert_eq!(
            store.runs_of_issue("rawphp/softfac__8", 1.into()).unwrap(),
            [inside_the_key_range]
        );
    }

    #[test]
    fn runs_of_issue_keeps_out_the_same_issue_of_a_repo_whose_name_ends_in_that_issue() {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        let plain = run_id("rawphp/softfac", 8, 1);
        let lookalike = run_id("rawphp/softfac__8", 8, 1);
        for (version, run) in (1..).zip([&plain, &lookalike]) {
            store
                .apply_factory(&run_event(owner, version, run, 1, 1), owner)
                .unwrap();
        }
        assert_eq!(
            store.runs_of_issue("rawphp/softfac", 8.into()).unwrap(),
            [plain]
        );
        assert_eq!(
            store.runs_of_issue("rawphp/softfac__8", 8.into()).unwrap(),
            [lookalike]
        );
    }
}

#[test]
fn statuses_gives_every_writers_status_of_the_project_by_machine() {
    let (_dir, mut store) = open();
    let project = ProjectId::random();
    let elsewhere = ProjectId::random();
    let mut machines = [
        MachineId::random(),
        MachineId::random(),
        MachineId::random(),
    ];
    for (at, machine) in machines.iter().enumerate() {
        let record = status(*machine, 1, project, at as u64, 1);
        store.apply_factory(&record, *machine).unwrap();
    }
    store
        .apply_factory(&status(machines[0], 2, elsewhere, 7, 1), machines[0])
        .unwrap();
    let statuses = store.statuses(project).unwrap();
    machines.sort();
    assert_eq!(
        statuses.iter().map(|(m, _)| *m).collect::<Vec<_>>(),
        machines
    );
    assert!(statuses.iter().all(|(_, s)| s.project == project));
    assert_eq!(store.statuses(elsewhere).unwrap().len(), 1);
    assert!(store.statuses(ProjectId::random()).unwrap().is_empty());
}

#[test]
fn highest_generation_is_the_highest_any_writer_has_for_the_project() {
    let (_dir, mut store) = open();
    let project = ProjectId::random();
    let elsewhere = ProjectId::random();
    let one = MachineId::random();
    let two = MachineId::random();
    assert_eq!(store.highest_generation(project).unwrap(), 0);
    store
        .apply_factory(&status(one, 1, project, 1, 3), one)
        .unwrap();
    store
        .apply_factory(&status(two, 1, project, 1, 7), two)
        .unwrap();
    store
        .apply_factory(&status(one, 2, elsewhere, 1, 90), one)
        .unwrap();
    assert_eq!(store.highest_generation(project).unwrap(), 7);
    assert_eq!(store.highest_generation(elsewhere).unwrap(), 90);
    // A run event's generation is not a status's.
    store
        .apply_factory(&run_event(one, 3, &run_id("a/b", 1, 1), 99, 1), one)
        .unwrap();
    assert_eq!(store.highest_generation(project).unwrap(), 7);
}

#[test]
fn held_and_session_turn_are_read_by_their_key() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let other = MachineId::random();
    let session = owned_session(&mut store, owner);
    assert_eq!(store.held(owner).unwrap(), None);
    assert_eq!(store.session_turn(session).unwrap(), None);
    store
        .apply_factory(&held(owner, 1, &["tomkaczocha", "rawphp"]), owner)
        .unwrap();
    store
        .apply_factory(&turn_record(owner, 2, session, 6), owner)
        .unwrap();
    assert_eq!(
        store.held(owner).unwrap(),
        Some(held_body(&["tomkaczocha", "rawphp"]))
    );
    assert_eq!(store.held(other).unwrap(), None);
    assert_eq!(
        store.session_turn(session).unwrap(),
        Some(turn_body(session, 6))
    );
    assert_eq!(store.session_turn(SessionId::random()).unwrap(), None);
}

/// Puts a factory row this build cannot read under `kind` and `id`, as a newer build would
/// have left it before a rollback: `body` is the record's body with a change this build does
/// not know.
fn insert_unreadable_factory(
    store: &Store,
    owner: MachineId,
    version: u64,
    kind: &str,
    id: &str,
    body: serde_json::Value,
) -> String {
    let record = serde_json::json!({
        "owner": owner.to_string(),
        "version": version,
        "kind": kind,
        "body": body,
    });
    assert!(serde_json::from_value::<FactoryRecord>(record.clone()).is_err());
    store
        .db
        .conn()
        .execute(
            "INSERT INTO factory_records (kind, id, owner, version, record)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                kind,
                id,
                owner.to_string(),
                version as i64,
                record.to_string()
            ],
        )
        .unwrap();
    record.to_string()
}

/// One writer's status this build cannot read must not hide the other writers' statuses, as
/// `sessions_of` leaves out a session it cannot read. Its generation still counts: a lease
/// checked against a lower one could be taken from a writer that holds a higher one.
#[test]
fn statuses_leave_out_a_status_they_cannot_read_and_give_the_rest() {
    let (_dir, mut store) = open();
    let project = ProjectId::random();
    let one = MachineId::random();
    let two = MachineId::random();
    let newer = MachineId::random();
    store
        .apply_factory(&status(one, 1, project, 1, 3), one)
        .unwrap();
    store
        .apply_factory(&status(two, 1, project, 1, 7), two)
        .unwrap();
    let mut body = serde_json::to_value(status_body(project, 1, 99)).unwrap();
    body["ready"] = serde_json::json!([{"from": "a newer build"}]);
    insert_unreadable_factory(
        &store,
        newer,
        1,
        "factory_status",
        &format!("{project}/{newer}"),
        body,
    );

    let statuses = store.statuses(project).unwrap();
    let mut expected = vec![
        (one, status_body(project, 1, 3)),
        (two, status_body(project, 1, 7)),
    ];
    expected.sort_by_key(|(machine, _)| *machine);
    assert_eq!(statuses, expected);
    assert_eq!(store.highest_generation(project).unwrap(), 99);
}

/// When a status's generation itself cannot be read, the highest generation is not known, so
/// it is an error rather than the highest of the rest.
#[test]
fn highest_generation_fails_on_a_status_whose_generation_it_cannot_read() {
    let (_dir, mut store) = open();
    let project = ProjectId::random();
    let one = MachineId::random();
    let newer = MachineId::random();
    store
        .apply_factory(&status(one, 1, project, 1, 7), one)
        .unwrap();
    for (at, generation) in [
        serde_json::json!("from a newer build"),
        serde_json::json!(-1),
        serde_json::Value::Null,
    ]
    .into_iter()
    .enumerate()
    {
        let mut body = serde_json::to_value(status_body(project, 1, 0)).unwrap();
        body["generation"] = generation.clone();
        store
            .db
            .conn()
            .execute(
                "DELETE FROM factory_records WHERE owner = ?1",
                params![newer.to_string()],
            )
            .unwrap();
        insert_unreadable_factory(
            &store,
            newer,
            at as u64 + 1,
            "factory_status",
            &format!("{project}/{newer}"),
            body,
        );
        assert!(
            store.highest_generation(project).is_err(),
            "generation {generation} was read as a number"
        );
        assert_eq!(store.statuses(project).unwrap().len(), 1);
    }
}

/// A run with an event left out would read as another run, so an event this build cannot
/// read is an error, as it is for `factory_since`.
#[test]
fn run_events_fail_on_an_event_they_cannot_read() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let run = run_id("a/b", 1, 1);
    store
        .apply_factory(&run_event(owner, 1, &run, 1, 1), owner)
        .unwrap();
    let FactoryBody::RunEvent(event) = run_event(owner, 2, &run, 1, 2).body else {
        unreachable!()
    };
    let mut body = serde_json::to_value(event).unwrap();
    body["generation"] = serde_json::json!("from a newer build");
    insert_unreadable_factory(
        &store,
        owner,
        2,
        "run_event",
        &format!("{run}/{owner}/2"),
        body,
    );
    assert!(matches!(store.run_events(&run), Err(StoreError::Json(_))));
}

/// A record read by its key that this build cannot read is an error, never read as absent.
#[test]
fn held_fails_on_a_record_it_cannot_read() {
    let (_dir, store) = open();
    let owner = MachineId::random();
    let mut body = serde_json::to_value(held_body(&["a"])).unwrap();
    body["logins"] = serde_json::json!("from a newer build");
    insert_unreadable_factory(&store, owner, 1, "machine_held", &owner.to_string(), body);
    assert!(matches!(store.held(owner), Err(StoreError::Json(_))));
}

#[test]
fn session_turn_fails_on_a_turn_it_cannot_read() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let session = owned_session(&mut store, owner);
    let mut body = serde_json::to_value(turn_body(session, 1)).unwrap();
    body["turn"] = serde_json::json!("from a newer build");
    insert_unreadable_factory(
        &store,
        owner,
        1,
        "session_turn",
        &format!("{session}/{owner}"),
        body,
    );
    assert!(matches!(
        store.session_turn(session),
        Err(StoreError::Json(_))
    ));
}

/// Puts `record` under `kind` and `id` whatever its own kind: a row `apply_factory` never
/// writes, since it keys every record by `FactoryRecord::key`.
fn insert_under_kind(store: &Store, kind: &str, id: &str, record: &FactoryRecord) {
    assert_ne!(record.body.kind(), kind);
    store
        .db
        .conn()
        .execute(
            "INSERT INTO factory_records (kind, id, owner, version, record)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                kind,
                id,
                record.owner.to_string(),
                record.version as i64,
                serde_json::to_string(record).unwrap()
            ],
        )
        .unwrap();
}

/// A row of one kind that holds another kind of record is an error for the reads that give
/// every row they find, never a row left out or read as absent.
#[test]
fn run_events_held_and_session_turn_fail_on_a_row_that_holds_another_kind() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let run = run_id("a/b", 1, 1);
    store
        .apply_factory(&run_event(owner, 1, &run, 1, 1), owner)
        .unwrap();
    insert_under_kind(
        &store,
        "run_event",
        &format!("{run}/{owner}/2"),
        &held(owner, 2, &["a"]),
    );
    assert!(matches!(store.run_events(&run), Err(StoreError::Sqlite(_))));

    let machine = MachineId::random();
    insert_under_kind(
        &store,
        "machine_held",
        &machine.to_string(),
        &turn_record(machine, 1, SessionId::random(), 1),
    );
    assert!(matches!(store.held(machine), Err(StoreError::Sqlite(_))));

    let session = owned_session(&mut store, machine);
    insert_under_kind(
        &store,
        "session_turn",
        &format!("{session}/{machine}"),
        &held(machine, 2, &["a"]),
    );
    assert!(matches!(
        store.session_turn(session),
        Err(StoreError::Sqlite(_))
    ));
}

/// A status row that holds another kind of record is left out, as a status this build cannot
/// read is: one bad row never hides the other writers' statuses.
#[test]
fn statuses_leave_out_a_row_that_holds_another_kind() {
    let (_dir, mut store) = open();
    let project = ProjectId::random();
    let one = MachineId::random();
    let other = MachineId::random();
    store
        .apply_factory(&status(one, 1, project, 1, 3), one)
        .unwrap();
    insert_under_kind(
        &store,
        "factory_status",
        &format!("{project}/{other}"),
        &held(other, 1, &["a"]),
    );
    assert_eq!(
        store.statuses(project).unwrap(),
        vec![(one, status_body(project, 1, 3))]
    );
}

/// A `host_run` record is keyed by its generation, so one whose generation the store cannot
/// hold as a number is refused as a status's or a run event's is.
#[test]
fn apply_factory_refuses_a_host_run_generation_above_what_the_store_can_hold() {
    use foundry_proto::factory::{HostRun, HostRunBody, VimsRun};

    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let host_run = |version, generation| FactoryRecord {
        owner,
        version,
        body: FactoryBody::HostRun(HostRun {
            run: run_id("a/b", 1, 1),
            generation,
            body: HostRunBody::Vims(VimsRun::default()),
        }),
    };
    let too_large = 1u64 << 63;
    assert!(matches!(
        store.apply_factory(&host_run(1, too_large), owner),
        Err(StoreError::TooLarge {
            what: "generation",
            ..
        })
    ));
    assert_eq!(factory_rows(&store), 0);
    assert_eq!(
        store
            .apply_factory(&host_run(2, too_large - 1), owner)
            .unwrap(),
        Applied::Stored
    );
}

/// A generation is stored inside the record, where the store reads it as a number it can
/// hold, so a status or run event whose generation it cannot hold is refused as a version
/// is.
#[test]
fn apply_factory_refuses_a_generation_above_what_the_store_can_hold() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let project = ProjectId::random();
    let run = run_id("a/b", 1, 1);
    let too_large = 1u64 << 63;
    for record in [
        status(owner, 1, project, 1, too_large),
        run_event(owner, 2, &run, too_large, 1),
    ] {
        assert!(matches!(
            store.apply_factory(&record, owner),
            Err(StoreError::TooLarge {
                what: "generation",
                ..
            })
        ));
    }
    assert_eq!(factory_rows(&store), 0);

    let highest = too_large - 1;
    for record in [
        status(owner, 3, project, 1, highest),
        run_event(owner, 4, &run, highest, 1),
    ] {
        assert_eq!(
            store.apply_factory(&record, owner).unwrap(),
            Applied::Stored
        );
    }
    assert_eq!(store.highest_generation(project).unwrap(), highest);
    assert_eq!(store.run_events(&run).unwrap()[0].generation, highest);
}

#[test]
fn the_factory_migration_runs_on_an_empty_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("foundry.db");
    std::fs::File::create(&path).unwrap();
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len());
    assert!(MIGRATIONS.len() >= 2);
    let owner = MachineId::random();
    assert_eq!(
        store.apply_factory(&held(owner, 1, &[]), owner).unwrap(),
        Applied::Stored
    );
    assert_eq!(store.own_next_factory_version().unwrap(), 1);
}

#[test]
fn the_factory_migration_runs_on_a_p1_database_and_leaves_records_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("foundry.db");
    let owner = MachineId::random();
    let snapshot = |conn: &rusqlite::Connection| -> Vec<(String, String, String, i64, String)> {
        let mut query = conn
            .prepare("SELECT kind, id, owner, version, record FROM records ORDER BY kind, id")
            .unwrap();
        query
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let before;
    {
        let mut conn = rusqlite::Connection::open(&path).unwrap();
        migrate(&mut conn, 1).unwrap();
        let mut p1 = Store {
            db: db::Db::new(conn),
            usage_rollup: RefCell::new(None),
            settings_cache: RefCell::new(None),
            faults: Default::default(),
        };
        for record in every_kind(owner, 5) {
            assert_eq!(p1.apply(&record, owner).unwrap(), Applied::Stored);
        }
        assert_eq!(p1.own_next_version().unwrap(), 1);
        before = snapshot(p1.db.conn());
        assert_eq!(before.len(), 4);
        assert_eq!(user_version(p1.db.conn()).unwrap(), 1);
    }
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len());
    assert_eq!(snapshot(store.db.conn()), before);
    assert_eq!(store.own_next_version().unwrap(), 2);
    assert_eq!(store.since(owner, 0).unwrap(), every_kind(owner, 5));
    for record in every_factory_kind(owner, 1) {
        assert_eq!(
            store.apply_factory(&record, owner).unwrap(),
            Applied::Stored
        );
    }
    assert_eq!(snapshot(store.db.conn()), before);
}

#[test]
fn the_factory_queries_order_only_by_a_generation_a_version_or_an_owner() {
    let source = include_str!("factory.rs").to_uppercase();
    assert!(!source.contains("$.BODY.TS"));
    let (before, rest) = source
        .split_once("CONST RUNS_CHANGED: &STR = \"")
        .expect("one query reads a run event's time");
    let (runs_changed, after) = rest.split_once('"').unwrap();
    assert!(runs_changed.contains("$.BODY.MS"));
    assert!(!runs_changed.contains("ORDER BY"));
    assert!(!before.contains("$.BODY.MS") && !after.contains("$.BODY.MS"));
    let (before, rest) = source
        .split_once("CONST PAGE_OF_SLOTS: &STR = \"")
        .expect("one query pages by the key, as #2171 asks");
    let (page_of_slots, after) = rest.split_once('"').unwrap();
    assert_eq!(page_of_slots.matches("ORDER BY").count(), 1);
    assert!(
        page_of_slots.ends_with("WHERE KIND = 'SCHEDULE_EVENT' AND ID > ?1 ORDER BY ID LIMIT ?2)")
    );
    let source = format!("{before}{after}");
    let mut found = 0;
    for (at, _) in source.match_indices("ORDER BY") {
        found += 1;
        let rest = &source[at + "ORDER BY".len()..];
        let clause = rest.split(['"', ';']).next().unwrap();
        // A string continued with `\` runs on to the next line; LIMIT ends the terms.
        let clause = clause.replace("\\\n", " ");
        let clause = clause.split("LIMIT").next().unwrap();
        // The generation's own comma is not a separator between terms.
        let clause = clause.replace("JSON_EXTRACT(RECORD, '$.BODY.GENERATION')", "GENERATION");
        for term in clause.split(',') {
            let term = term.trim();
            let allowed = ["VERSION", "OWNER", "GENERATION"];
            assert!(allowed.contains(&term), "orders by {term:?}");
        }
    }
    assert!(found > 0, "run_events orders its result");
}

/// Every session's turn by the P1 owner rule, in one read; same answers as `session_turn`.
#[test]
fn session_turns_give_every_turn_of_its_owner_and_match_the_per_key_read() {
    let (_dir, mut store) = open();
    assert!(store.session_turns().unwrap().is_empty());
    let a = MachineId::random();
    let b = MachineId::random();
    let one = owned_session(&mut store, a);
    let two = owned_session(&mut store, b);
    let three = owned_session(&mut store, a);
    for (owner, session, turn) in [(a, one, 1), (b, two, 2), (a, three, 3)] {
        store
            .apply_factory(&turn_record(owner, 1, session, turn), owner)
            .unwrap();
    }
    // A turn from a machine that does not own the session is not the session's.
    store.apply_factory(&turn_record(b, 1, one, 9), b).unwrap();
    // A turn with no P1 record of its session is not given.
    let orphan = SessionId::random();
    store
        .apply_factory(&turn_record(a, 2, orphan, 4), a)
        .unwrap();
    // A session whose only turn is a non-owner's has none.
    let only_other = owned_session(&mut store, a);
    store
        .apply_factory(&turn_record(b, 1, only_other, 5), b)
        .unwrap();
    let turns = store.session_turns().unwrap();
    assert_eq!(turns.len(), 3);
    assert!(!turns.contains_key(&only_other));
    assert_eq!(turns[&one], turn_body(one, 1));
    assert_eq!(turns[&two], turn_body(two, 2));
    assert_eq!(turns[&three], turn_body(three, 3));
    for session in [one, two, three, orphan, only_other] {
        assert_eq!(
            turns.get(&session),
            store.session_turn(session).unwrap().as_ref()
        );
    }
}

/// A deleted P1 session's turn is not given, and a turn of it that cannot be read is not
/// looked at, so it fails nothing.
#[test]
fn session_turns_leave_out_a_deleted_session_even_with_an_unreadable_turn() {
    let (_dir, mut store) = open();
    let a = MachineId::random();
    let live = owned_session(&mut store, a);
    store.apply_factory(&turn_record(a, 1, live, 1), a).unwrap();
    let id = owned_session(&mut store, a);
    let AnyRecord::Session(mut gone) = session_named(a, 2, id) else {
        unreachable!();
    };
    gone.deleted = true;
    store.apply(&AnyRecord::Session(gone), a).unwrap();
    store.apply_factory(&turn_record(a, 2, id, 1), a).unwrap();
    let turns = store.session_turns().unwrap();
    assert!(!turns.contains_key(&id));
    assert_eq!(turns[&live], turn_body(live, 1));
    // Its turn row now cannot be read: still not looked at.
    store
        .db
        .conn()
        .execute(
            "UPDATE factory_records SET record = '{\"kind\":\"printer\"}' \
             WHERE kind = 'session_turn' AND id = ?1",
            params![format!("{id}/{a}")],
        )
        .unwrap();
    let turns = store.session_turns().unwrap();
    assert_eq!(turns.len(), 1);
    assert!(!turns.contains_key(&id));
}

/// A P1 session row whose id is not spelt as this build writes one is a key no
/// `session_turn(session)` finds, so it is left out, not an error.
#[test]
fn session_turns_leave_out_a_session_keyed_by_an_id_spelt_otherwise() {
    for spell in [
        (|id: SessionId| id.to_string().to_uppercase()) as fn(SessionId) -> String,
        |id| id.0.simple().to_string(),
        |_| "not-a-session".to_owned(),
    ] {
        let (_dir, mut store) = open();
        let a = MachineId::random();
        let good = owned_session(&mut store, a);
        store.apply_factory(&turn_record(a, 1, good, 1), a).unwrap();
        let other = owned_session(&mut store, a);
        store
            .apply_factory(&turn_record(a, 2, other, 2), a)
            .unwrap();
        let text = spell(other);
        assert_ne!(text, other.to_string());
        store
            .db
            .conn()
            .execute(
                "UPDATE records SET id = ?2 WHERE kind = 'session' AND id = ?1",
                params![other.to_string(), text],
            )
            .unwrap();
        store
            .db
            .conn()
            .execute(
                "UPDATE factory_records SET id = ?2 WHERE kind = 'session_turn' AND id = ?1",
                params![format!("{other}/{a}"), format!("{text}/{a}")],
            )
            .unwrap();
        let turns = store.session_turns().unwrap();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[&good], turn_body(good, 1));
    }
}

/// A `machine_held` row keyed by a machine id spelt otherwise is a key no `held(machine)`
/// names, so it is left out, not an error.
#[test]
fn helds_leave_out_a_machine_keyed_by_an_id_spelt_otherwise() {
    for spell in [
        (|id: MachineId| id.to_string().to_uppercase()) as fn(MachineId) -> String,
        |id| id.0.simple().to_string(),
    ] {
        let (_dir, mut store) = open();
        let a = MachineId::random();
        let b = MachineId::random();
        store.apply_factory(&held(a, 1, &["x"]), a).unwrap();
        store.apply_factory(&held(b, 1, &["y"]), b).unwrap();
        let text = spell(b);
        assert_ne!(text, b.to_string());
        store
            .db
            .conn()
            .execute(
                "UPDATE factory_records SET id = ?2 WHERE kind = 'machine_held' AND id = ?1",
                params![b.to_string(), text],
            )
            .unwrap();
        let helds = store.helds().unwrap();
        assert_eq!(helds.len(), 1);
        assert_eq!(helds[&a], held_body(&["x"]));
        assert_eq!(store.held(b).unwrap(), None);
    }
}

/// A held row that cannot be decoded, one a newer build wrote before a rollback, is left out
/// with one warning that names its machine and nothing of the record, and the other machines'
/// rows are read as usual, in the one query. The warning is not given again for the same row
/// at the same version while the store is open, so a read every tick does not repeat it.
#[test]
fn helds_leave_out_a_row_that_cannot_be_decoded_and_warn_of_its_machine() {
    let spoilings: [fn(MachineId) -> String; 2] = [
        // Not JSON.
        |_| r#"{"owner": "someone-secret"#.to_owned(),
        // JSON, with a value of the wrong type that serde's own text would quote.
        |b| {
            let mut record = serde_json::to_value(held(b, 1, &["y"])).unwrap();
            record["body"]["logins"] = serde_json::json!("someone-secret");
            record.to_string()
        },
    ];
    for spoil in spoilings {
        let (_dir, mut store) = open();
        let a = MachineId::random();
        let b = MachineId::random();
        store.apply_factory(&held(a, 1, &["x"]), a).unwrap();
        store.apply_factory(&held(b, 1, &["y"]), b).unwrap();
        let changed = store
            .db
            .conn()
            .execute(
                "UPDATE factory_records SET record = ?2 WHERE kind = 'machine_held' AND id = ?1",
                params![b.to_string(), spoil(b)],
            )
            .unwrap();
        assert_eq!(changed, 1);

        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        let before = Store::factory_queries();
        let helds = store.helds().unwrap();
        assert_eq!(Store::factory_queries() - before, 1);
        drop(_capture);

        assert_eq!(helds, BTreeMap::from([(a, held_body(&["x"]))]));
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains(&b.to_string()), "{warnings:?}");
        assert!(!warnings[0].contains(&a.to_string()), "{warnings:?}");
        assert!(!warnings[0].contains("someone-secret"), "{warnings:?}");

        // A read of the same row again does not warn again; the row written again at another
        // version, still unreadable, does.
        let _capture = logged.capture();
        assert_eq!(store.helds().unwrap().len(), 1);
        assert_eq!(logged.warnings().len(), 1, "{:?}", logged.warnings());
        store
            .db
            .conn()
            .execute(
                "UPDATE factory_records SET version = 2 WHERE kind = 'machine_held' AND id = ?1",
                params![b.to_string()],
            )
            .unwrap();
        assert_eq!(store.helds().unwrap().len(), 1);
        assert_eq!(store.helds().unwrap().len(), 1);
        drop(_capture);
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[1].contains(&b.to_string()), "{warnings:?}");
    }
}

/// Each machine whose held row cannot be decoded is warned of on its own, though the rows are
/// at one version, and none again on the next read. What was warned of is kept with the
/// connection only: nothing is added to the store's file.
#[test]
fn helds_warn_of_each_unreadable_machine_once() {
    let (_dir, mut store) = open();
    let (a, b, c) = (
        MachineId::random(),
        MachineId::random(),
        MachineId::random(),
    );
    for machine in [a, b, c] {
        store
            .apply_factory(&held(machine, 1, &["x"]), machine)
            .unwrap();
    }
    store
        .db
        .conn()
        .execute(
            "UPDATE factory_records SET record = 'not json' \
             WHERE kind = 'machine_held' AND id IN (?1, ?2)",
            params![a.to_string(), b.to_string()],
        )
        .unwrap();

    let logged = crate::test_log::Logged::default();
    let _capture = logged.capture();
    assert_eq!(
        store.helds().unwrap(),
        BTreeMap::from([(c, held_body(&["x"]))])
    );
    assert_eq!(store.helds().unwrap().len(), 1);
    drop(_capture);

    let warnings = logged.warnings();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    for machine in [a, b] {
        assert_eq!(
            warnings
                .iter()
                .filter(|w| w.contains(&machine.to_string()))
                .count(),
            1,
            "{warnings:?}"
        );
    }
    let in_file: i64 = store
        .db
        .conn()
        .query_row(
            "SELECT count(*) FROM main.sqlite_master WHERE name = 'factory_unreadable_warned'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(in_file, 0);
}

/// A held read that fails otherwise than on a record that cannot be decoded, here a record
/// cell that is not text, still fails the whole read.
#[test]
fn helds_fail_on_a_row_whose_record_is_not_text() {
    let (_dir, mut store) = open();
    let a = MachineId::random();
    let b = MachineId::random();
    store.apply_factory(&held(a, 1, &["x"]), a).unwrap();
    store.apply_factory(&held(b, 1, &["y"]), b).unwrap();
    store
        .db
        .conn()
        .execute(
            "UPDATE factory_records SET record = X'00' WHERE kind = 'machine_held' AND id = ?1",
            params![b.to_string()],
        )
        .unwrap();
    let error = store.helds().unwrap_err();
    assert!(matches!(error, StoreError::Sqlite(_)), "{error}");
}

#[test]
fn helds_give_every_machines_holdings_and_match_the_per_key_read() {
    let (_dir, mut store) = open();
    assert!(store.helds().unwrap().is_empty());
    let a = MachineId::random();
    let b = MachineId::random();
    let none = MachineId::random();
    store.apply_factory(&held(a, 1, &["x"]), a).unwrap();
    store.apply_factory(&held(b, 1, &["y", "z"]), b).unwrap();
    let helds = store.helds().unwrap();
    assert_eq!(helds.len(), 2);
    assert_eq!(helds[&a], held_body(&["x"]));
    assert_eq!(helds[&b], held_body(&["y", "z"]));
    for machine in [a, b, none] {
        assert_eq!(helds.get(&machine), store.held(machine).unwrap().as_ref());
    }
}

/// A turn row that cannot be decoded, and a row of either bulk read that holds another kind of
/// record, is an error that names the row's key, never a row left out, and never shows the
/// record's contents. A held row that cannot be decoded is left out: see
/// [`helds_leave_out_a_row_that_cannot_be_decoded_and_warn_of_its_machine`].
#[test]
fn bulk_reads_fail_naming_the_key_on_an_unreadable_row_or_another_kind() {
    let (_dir, mut store) = open();
    let a = MachineId::random();
    let session = owned_session(&mut store, a);
    insert_unreadable_factory(
        &store,
        a,
        1,
        "session_turn",
        &format!("{session}/{a}"),
        serde_json::json!({"secret-login": "hunter2"}),
    );
    let error = store.session_turns().unwrap_err();
    assert!(matches!(error, StoreError::Json(_)), "{error}");
    assert!(
        error.to_string().contains(&format!("{session}/{a}")),
        "{error}"
    );
    assert!(!error.to_string().contains("hunter2"), "{error}");

    // A value of the wrong type is not quoted either, though serde's own text would quote it.
    store
        .db
        .conn()
        .execute(
            "DELETE FROM factory_records WHERE kind = 'session_turn'",
            [],
        )
        .unwrap();
    let mut body = serde_json::to_value(turn_body(session, 1)).unwrap();
    body["turn"] = serde_json::json!("someone-secret");
    let key = format!("{session}/{a}");
    let json = insert_unreadable_factory(&store, a, 2, "session_turn", &key, body);
    let raw = serde_json::from_str::<FactoryRecord>(&json)
        .unwrap_err()
        .to_string();
    assert!(raw.contains("someone-secret"), "{raw}");
    let error = store.session_turns().unwrap_err();
    assert!(matches!(error, StoreError::Json(_)), "{error}");
    assert!(error.to_string().contains(&key), "{error}");
    assert!(!error.to_string().contains("someone-secret"), "{error}");

    let (_dir, mut store) = open();
    let machine = MachineId::random();
    let session = owned_session(&mut store, machine);
    insert_under_kind(
        &store,
        "session_turn",
        &format!("{session}/{machine}"),
        &held(machine, 2, &["a"]),
    );
    let error = store.session_turns().unwrap_err();
    assert!(matches!(error, StoreError::Sqlite(_)), "{error}");
    assert!(error.to_string().contains(&session.to_string()), "{error}");
    insert_under_kind(
        &store,
        "machine_held",
        &machine.to_string(),
        &turn_record(machine, 1, session, 1),
    );
    let error = store.helds().unwrap_err();
    assert!(matches!(error, StoreError::Sqlite(_)), "{error}");
    assert!(error.to_string().contains(&machine.to_string()), "{error}");
}

/// `host_runs` answers the newest record (the highest generation) of each run of the repo, from
/// whichever machine wrote it, folding the repo's case and leaving other repos' runs out.
#[test]
fn host_runs_gives_the_newest_generation_of_each_run_of_the_repo_only() {
    use foundry_proto::factory::{HostRun, HostRunBody, VimsRun};

    let (_dir, mut store) = open();
    let (one, two) = (MachineId::random(), MachineId::random());
    let mut put = |owner, version, run: &RunId, generation| {
        let record = FactoryRecord {
            owner,
            version,
            body: FactoryBody::HostRun(HostRun {
                run: run.clone(),
                generation,
                body: HostRunBody::Vims(VimsRun::default()),
            }),
        };
        assert_eq!(
            store.apply_factory(&record, owner).unwrap(),
            Applied::Stored
        );
    };
    let (a, b) = (run_id("Acme/Widgets", 1, 1), run_id("acme/widgets", 2, 1));
    put(one, 1, &a, 3);
    put(two, 1, &a, 7);
    put(one, 2, &a, 5);
    put(one, 3, &b, 2);
    put(one, 4, &run_id("acme/other", 1, 1), 9);
    put(one, 5, &run_id("acme/widgets__more", 1, 1), 9);
    let found = store.host_runs("ACME/widgets").unwrap();
    let found: Vec<(RunId, u64)> = found.into_iter().map(|h| (h.run, h.generation)).collect();
    assert_eq!(found, vec![(a, 7), (b, 2)]);
    assert!(store.host_runs("acme/none").unwrap().is_empty());
    assert!(store.host_runs("not a repo").unwrap().is_empty());
}

/// A `host_run` row of the repo that this build cannot read stops `host_runs` with an error
/// naming its key, beside a good row: the record is the only note of what was sent to the host,
/// so skipping it would let the next create start from an empty record.
#[test]
fn host_runs_fails_on_a_row_of_the_repo_it_cannot_read_naming_its_key() {
    use foundry_proto::factory::{HostRun, HostRunBody, VimsRun};

    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let good = HostRun {
        run: run_id("acme/widgets", 7, 1),
        generation: 1,
        body: HostRunBody::Vims(VimsRun::default()),
    };
    store
        .apply_factory(&fr(owner, 1, FactoryBody::HostRun(good.clone())), owner)
        .unwrap();
    let bad = HostRun {
        run: run_id("acme/widgets", 8, 1),
        ..good
    };
    let mut body = serde_json::to_value(&bad).unwrap();
    body["generation"] = serde_json::json!("from a newer build");
    let key = format!("{}/{}", bad.run, bad.generation);
    insert_unreadable_factory(&store, owner, 2, "host_run", &key, body);
    let error = store.host_runs("acme/widgets").unwrap_err();
    assert!(matches!(error, StoreError::Json(_)), "{error}");
    assert!(error.to_string().contains(&key), "{error}");
}

/// `host_runs` decodes only each run's newest generation, picked by key: an older generation's
/// row is never read again, so one this build cannot read does not stop the read.
#[test]
fn host_runs_never_decodes_a_generation_older_than_the_runs_newest() {
    use foundry_proto::factory::{HostRun, HostRunBody, VimsRun};

    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let newest = HostRun {
        run: run_id("acme/widgets", 7, 1),
        generation: 12,
        body: HostRunBody::Vims(VimsRun::default()),
    };
    store
        .apply_factory(&fr(owner, 5, FactoryBody::HostRun(newest.clone())), owner)
        .unwrap();
    let mut body = serde_json::to_value(&newest).unwrap();
    body["generation"] = serde_json::json!("from an older build");
    // Generation 9 sorts after 12 as text: the pick is by number.
    let old = format!("{}/9", newest.run);
    insert_unreadable_factory(&store, owner, 2, "host_run", &old, body);
    assert_eq!(store.host_runs("acme/widgets").unwrap(), vec![newest]);
}

#[test]
fn host_runs_beside_gives_the_newest_generation_of_each_run_of_every_other_repo() {
    use foundry_proto::factory::{HostRun, HostRunBody, VimsRun};

    let (_dir, mut store) = open();
    let (one, two) = (MachineId::random(), MachineId::random());
    let mut put = |owner, version, run: &RunId, generation| {
        let record = FactoryRecord {
            owner,
            version,
            body: FactoryBody::HostRun(HostRun {
                run: run.clone(),
                generation,
                body: HostRunBody::Vims(VimsRun::default()),
            }),
        };
        assert_eq!(
            store.apply_factory(&record, owner).unwrap(),
            Applied::Stored
        );
    };
    let other = run_id("acme/other", 1, 1);
    let gadgets = run_id("acme/gadgets", 4, 1);
    let more = run_id("acme/widgets__more", 1, 1);
    put(one, 1, &run_id("Acme/Widgets", 1, 1), 3);
    put(one, 2, &other, 2);
    put(two, 1, &other, 5);
    put(one, 3, &gadgets, 1);
    put(one, 4, &more, 9);
    let found = store.host_runs_beside("ACME/widgets").unwrap();
    let found: Vec<(RunId, u64)> = found.into_iter().map(|h| (h.run, h.generation)).collect();
    assert_eq!(found, vec![(gadgets, 1), (other, 5), (more, 9)]);
}

#[test]
fn host_runs_beside_leaves_out_a_row_of_another_repo_it_cannot_read() {
    use foundry_proto::factory::{HostRun, HostRunBody, VimsRun};

    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let good = HostRun {
        run: run_id("acme/tools", 2, 1),
        generation: 1,
        body: HostRunBody::Vims(VimsRun::default()),
    };
    store
        .apply_factory(&fr(owner, 2, FactoryBody::HostRun(good.clone())), owner)
        .unwrap();
    let bad = HostRun {
        run: run_id("acme/gadgets", 8, 1),
        generation: 1,
        body: HostRunBody::Vims(VimsRun::default()),
    };
    let mut body = serde_json::to_value(&bad).unwrap();
    body["generation"] = serde_json::json!("from a newer build");
    let key = format!("{}/{}", bad.run, bad.generation);
    insert_unreadable_factory(&store, owner, 1, "host_run", &key, body);
    assert_eq!(store.host_runs_beside("acme/widgets").unwrap(), vec![good]);
    assert!(store.host_runs("acme/gadgets").is_err());
}

#[test]
fn host_runs_beside_never_decodes_a_row_of_the_repo_it_leaves_out() {
    use foundry_proto::factory::{HostRun, HostRunBody, VimsRun};

    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let other = HostRun {
        run: run_id("acme/gadgets", 1, 1),
        generation: 1,
        body: HostRunBody::Vims(VimsRun::default()),
    };
    store
        .apply_factory(&fr(owner, 1, FactoryBody::HostRun(other.clone())), owner)
        .unwrap();
    let own = HostRun {
        run: run_id("acme/widgets", 8, 1),
        ..other.clone()
    };
    let mut body = serde_json::to_value(&own).unwrap();
    body["generation"] = serde_json::json!("from a newer build");
    let key = format!("{}/{}", own.run, own.generation);
    insert_unreadable_factory(&store, owner, 2, "host_run", &key, body);
    assert_eq!(store.host_runs_beside("ACME/widgets").unwrap(), vec![other]);
    assert!(store.host_runs("acme/widgets").is_err());
}

#[test]
fn host_runs_beside_warns_once_about_a_row_it_cannot_read_and_again_when_it_is_rewritten() {
    use foundry_proto::factory::{HostRun, HostRunBody, VimsRun};

    let (_dir, store) = open();
    let bad = HostRun {
        run: run_id("acme/gadgets", 8, 1),
        generation: 1,
        body: HostRunBody::Vims(VimsRun::default()),
    };
    let mut body = serde_json::to_value(&bad).unwrap();
    body["generation"] = serde_json::json!("from a newer build");
    let key = format!("{}/{}", bad.run, bad.generation);
    insert_unreadable_factory(&store, MachineId::random(), 1, "host_run", &key, body);
    let logged = crate::test_log::Logged::default();
    let _guard = logged.capture();
    for _ in 0..3 {
        assert!(store.host_runs_beside("acme/widgets").unwrap().is_empty());
    }
    let warnings = logged.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains(&key), "{warnings:?}");
    store
        .db
        .conn()
        .execute(
            "UPDATE factory_records SET version = 2 WHERE kind = 'host_run' AND id = ?1",
            params![key],
        )
        .unwrap();
    for _ in 0..2 {
        assert!(store.host_runs_beside("acme/widgets").unwrap().is_empty());
    }
    assert_eq!(logged.warnings().len(), 2, "{:?}", logged.warnings());
}

#[test]
fn host_runs_beside_leaves_out_a_row_whose_key_names_no_run() {
    use foundry_proto::factory::{HostRun, HostRunBody, VimsRun};

    let (_dir, store) = open();
    let owner = MachineId::random();
    let bad = HostRun {
        run: run_id("acme/gadgets", 1, 1),
        generation: 1,
        body: HostRunBody::Vims(VimsRun::default()),
    };
    let mut body = serde_json::to_value(&bad).unwrap();
    body["generation"] = serde_json::json!("from a newer build");
    insert_unreadable_factory(&store, owner, 1, "host_run", "not-a-run/1", body);
    assert!(store.host_runs_beside("acme/widgets").unwrap().is_empty());
}

fn vims_host_run(run: &RunId, generation: u64, roles: &[&str]) -> foundry_proto::factory::HostRun {
    use foundry_proto::factory::{HostRun, HostRunBody, VimsRun};

    let workspaces = roles
        .iter()
        .map(|role| {
            serde_json::from_value(serde_json::json!({
                "role": role,
                "source": "https://github.com/acme/tools",
                "commit": "c0ffee",
            }))
            .unwrap()
        })
        .collect();
    HostRun {
        run: run.clone(),
        generation,
        body: HostRunBody::Vims(VimsRun {
            workspaces,
            excused: Vec::new(),
            turn_mode: Default::default(),
            placed_by: None,
        }),
    }
}

fn put_host_run(
    store: &mut Store,
    owner: MachineId,
    version: u64,
    host: &foundry_proto::factory::HostRun,
) {
    assert_eq!(
        store
            .apply_factory(
                &fr(owner, version, FactoryBody::HostRun(host.clone())),
                owner
            )
            .unwrap(),
        Applied::Stored
    );
}

fn rewrite_host_run_in_place(
    store: &Store,
    owner: MachineId,
    host: &foundry_proto::factory::HostRun,
) {
    let key = format!("{}/{}", host.run, host.generation);
    let version: i64 = store
        .db
        .conn()
        .query_row(
            "SELECT version FROM factory_records WHERE kind = 'host_run' AND id = ?1",
            params![key],
            |row| row.get(0),
        )
        .unwrap();
    let record = fr(
        owner,
        version.try_into().unwrap(),
        FactoryBody::HostRun(host.clone()),
    );
    let changed = store
        .db
        .conn()
        .execute(
            "UPDATE factory_records SET record = ?2 WHERE kind = 'host_run' AND id = ?1",
            params![key, serde_json::to_string(&record).unwrap()],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

#[test]
fn host_runs_beside_reads_an_ended_runs_record_once_a_start_and_a_running_runs_each_pass() {
    let (dir, mut store) = open();
    let owner = MachineId::random();
    let (ended, running) = (run_id("acme/gadgets", 1, 1), run_id("acme/tools", 2, 1));
    put_host_run(&mut store, owner, 1, &vims_host_run(&ended, 1, &["build"]));
    let ended_newest = vims_host_run(&ended, 2, &[]);
    put_host_run(&mut store, owner, 2, &ended_newest);
    let running_newest = vims_host_run(&running, 1, &["build"]);
    put_host_run(&mut store, owner, 3, &running_newest);
    assert_eq!(
        store.host_runs_beside("acme/widgets").unwrap(),
        vec![ended_newest, running_newest]
    );

    let ended_rewritten = vims_host_run(&ended, 2, &["g1"]);
    rewrite_host_run_in_place(&store, owner, &ended_rewritten);
    let running_rewritten = vims_host_run(&running, 1, &["build", "g1"]);
    rewrite_host_run_in_place(&store, owner, &running_rewritten);
    for _ in 0..3 {
        assert_eq!(
            store.host_runs_beside("acme/widgets").unwrap(),
            vec![running_rewritten.clone()]
        );
    }
    assert_eq!(
        store.host_runs("acme/gadgets").unwrap(),
        vec![ended_rewritten.clone()]
    );

    drop(store);
    let store = Store::open(dir.path().join("foundry.db")).unwrap();
    assert_eq!(
        store.host_runs_beside("acme/widgets").unwrap(),
        vec![ended_rewritten, running_rewritten]
    );
}

#[test]
fn host_runs_beside_reads_a_remembered_run_again_once_a_newer_generation_or_version_is_stored() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let (resumed, rewritten) = (run_id("acme/gadgets", 1, 1), run_id("acme/tools", 2, 1));
    put_host_run(&mut store, owner, 1, &vims_host_run(&resumed, 1, &[]));
    put_host_run(&mut store, owner, 2, &vims_host_run(&rewritten, 1, &[]));
    assert_eq!(store.host_runs_beside("acme/widgets").unwrap().len(), 2);
    assert!(store.host_runs_beside("acme/widgets").unwrap().is_empty());

    let resumed_newest = vims_host_run(&resumed, 2, &["r1"]);
    put_host_run(&mut store, owner, 3, &resumed_newest);
    let rewritten_newest = vims_host_run(&rewritten, 1, &["build"]);
    put_host_run(&mut store, owner, 4, &rewritten_newest);
    for _ in 0..2 {
        assert_eq!(
            store.host_runs_beside("acme/widgets").unwrap(),
            vec![resumed_newest.clone(), rewritten_newest.clone()]
        );
    }

    let rewritten_ended = vims_host_run(&rewritten, 1, &[]);
    put_host_run(&mut store, owner, 5, &rewritten_ended);
    assert_eq!(
        store.host_runs_beside("acme/widgets").unwrap(),
        vec![resumed_newest.clone(), rewritten_ended]
    );
    assert_eq!(
        store.host_runs_beside("acme/widgets").unwrap(),
        vec![resumed_newest]
    );
}

#[test]
fn host_runs_beside_reads_every_run_each_count_while_the_store_cannot_remember_an_ended_one() {
    let (_dir, mut store) = open();
    let owner = MachineId::random();
    let ended = vims_host_run(&run_id("acme/gadgets", 1, 1), 1, &[]);
    put_host_run(&mut store, owner, 1, &ended);
    let running = vims_host_run(&run_id("acme/tools", 2, 1), 1, &["build"]);
    put_host_run(&mut store, owner, 2, &running);

    store.refuse_writes(true);
    for _ in 0..2 {
        assert_eq!(
            store.host_runs_beside("acme/widgets").unwrap(),
            vec![ended.clone(), running.clone()]
        );
    }

    store.refuse_writes(false);
    assert_eq!(
        store.host_runs_beside("acme/widgets").unwrap(),
        vec![ended, running.clone()]
    );
    assert_eq!(
        store.host_runs_beside("acme/widgets").unwrap(),
        vec![running]
    );
}

#[test]
fn a_peers_factory_catch_up_is_kept_across_a_reopen_and_a_finished_one_stays_finished() {
    let (dir, mut store) = open();
    let (peer, other) = (MachineId::random(), MachineId::random());
    assert_eq!(store.factory_catch_up(peer).unwrap(), CatchUp::default());
    assert_eq!(CatchUp::default().spoke, None);

    store.note_factory_link(peer, 8).unwrap();
    assert_eq!(
        store.factory_catch_up(peer).unwrap(),
        CatchUp {
            spoke: Some(8),
            done: None
        }
    );
    // The protocol noted is the last link's, so a lower one replaces a higher.
    store.note_factory_link(peer, 7).unwrap();
    assert_eq!(store.factory_catch_up(peer).unwrap().spoke, Some(7));
    store.factory_caught_up(peer, 8).unwrap();
    // A catch-up that ran to its end stays so: a later link on a lower protocol, or a catch-up
    // noted on one, changes only the protocol of the last link.
    store.note_factory_link(peer, 7).unwrap();
    store.factory_caught_up(peer, 7).unwrap();
    let kept = CatchUp {
        spoke: Some(7),
        done: Some(8),
    };
    assert_eq!(store.factory_catch_up(peer).unwrap(), kept);
    assert_eq!(store.factory_catch_up(other).unwrap(), CatchUp::default());

    drop(store);
    let store = Store::open(dir.path().join("foundry.db")).unwrap();
    assert_eq!(store.factory_catch_up(peer).unwrap(), kept);
    assert_eq!(store.factory_catch_up(other).unwrap(), CatchUp::default());
}

#[test]
fn a_catch_up_finished_on_a_link_never_noted_notes_that_link() {
    let (_dir, mut store) = open();
    let peer = MachineId::random();
    store.factory_caught_up(peer, 8).unwrap();
    assert_eq!(
        store.factory_catch_up(peer).unwrap(),
        CatchUp {
            spoke: Some(8),
            done: Some(8)
        }
    );
}

#[test]
fn usage_rows_are_one_a_minute_read_in_order_and_forgotten_before_a_time() {
    let (_dir, mut store) = open();
    store.record_usage(180, 30.0, 33.0).unwrap();
    store.record_usage(60, 10.0, 11.0).unwrap();
    store.record_usage(120, 20.0, 22.0).unwrap();
    store.record_usage(120, 99.0, 99.0).unwrap();
    let row = |at, cpu, memory| UsageRow { at, cpu, memory };
    assert_eq!(
        store.usage_since(i64::MIN).unwrap(),
        vec![
            row(60, 10.0, 11.0),
            row(120, 20.0, 22.0),
            row(180, 30.0, 33.0)
        ],
        "a second row in a minute is ignored"
    );
    assert_eq!(
        store.usage_since(120).unwrap(),
        vec![row(120, 20.0, 22.0), row(180, 30.0, 33.0)]
    );
    store.forget_usage_before(120).unwrap();
    assert_eq!(
        store.usage_since(i64::MIN).unwrap(),
        vec![row(120, 20.0, 22.0), row(180, 30.0, 33.0)]
    );
}

#[test]
fn usage_rows_are_not_records_and_never_sync() {
    let (_dir, mut store) = open();
    let me = MachineId::random();
    store.record_usage(60, 10.0, 11.0).unwrap();
    assert!(store.since(me, 0).unwrap().is_empty());
    assert!(store.versions().unwrap().is_empty());
}

mod cleanups {
    use super::*;
    use crate::store::cleanups::{Cleaned, Cleanup, CleanupState};

    const DAY: i64 = 86_400;
    const NOW: i64 = 1_800_000_000;

    fn cleaned() -> Cleaned {
        Cleaned {
            project: Some(ProjectId(uuid::Uuid::from_u128(2))),
            workspace: Some(WorkspaceId(uuid::Uuid::from_u128(1))),
            name: Some("printer".into()),
            kind: "worktree",
            reason: "archived by hand",
        }
    }

    fn started(store: &mut Store, at: i64) -> i64 {
        store
            .start_cleanup(WorkspaceId::random(), at, &cleaned())
            .unwrap()
    }

    fn ended(store: &mut Store, at: i64, bytes: Option<u64>) -> i64 {
        let id = started(store, at);
        if let Some(bytes) = bytes {
            store.measure_cleanup(id, bytes).unwrap();
        }
        store.finish_cleanup(id, at).unwrap();
        id
    }

    fn only(rows: Vec<Cleanup>) -> Cleanup {
        let [row] = <[Cleanup; 1]>::try_from(rows).unwrap();
        row
    }

    fn ids(rows: &[Cleanup]) -> Vec<i64> {
        rows.iter().map(|row| row.id).collect()
    }

    #[test]
    fn a_cleanup_waits_from_its_start_and_is_done_at_its_end() {
        let (_dir, mut store) = open();
        let folder = WorkspaceId::random();
        let id = store.start_cleanup(folder, NOW, &cleaned()).unwrap();
        let waiting = Cleanup {
            id,
            at: NOW,
            ended: None,
            project: cleaned().project,
            workspace: cleaned().workspace,
            name: Some("printer".into()),
            kind: "worktree".into(),
            reason: "archived by hand".into(),
            folder: Some(folder),
            state: CleanupState::Waiting,
            bytes: None,
            tries: 0,
            error: None,
        };
        assert_eq!(store.open_cleanups().unwrap(), vec![waiting.clone()]);
        assert_eq!(store.done_cleanups(None).unwrap(), Vec::new());

        store.measure_cleanup(id, 4096).unwrap();
        store.finish_cleanup(id, NOW + 5).unwrap();

        assert_eq!(store.open_cleanups().unwrap(), Vec::new());
        assert_eq!(
            store.done_cleanups(None).unwrap(),
            vec![Cleanup {
                ended: Some(NOW + 5),
                state: CleanupState::Done,
                bytes: Some(4096),
                ..waiting
            }]
        );
    }

    #[test]
    fn a_row_with_nothing_known_reads_back_empty() {
        let (_dir, mut store) = open();
        let unknown = Cleaned {
            project: None,
            workspace: None,
            name: None,
            kind: "unknown",
            reason: "left by an earlier run",
        };
        store
            .start_cleanup(WorkspaceId::random(), NOW, &unknown)
            .unwrap();
        let row = only(store.open_cleanups().unwrap());
        assert_eq!((row.project, row.workspace, row.name), (None, None, None));
        assert_eq!(row.kind, "unknown");
    }

    #[test]
    fn a_removal_in_place_is_done_with_no_size_and_no_folder() {
        let (_dir, mut store) = open();
        store
            .record_cleanup_in_place(NOW, NOW + 2, &cleaned())
            .unwrap();
        let row = only(store.done_cleanups(None).unwrap());
        assert_eq!((row.at, row.ended), (NOW, Some(NOW + 2)));
        assert_eq!((row.folder, row.bytes, row.tries), (None, None, 0));
        assert_eq!(row.reason, "archived by hand");
    }

    #[test]
    fn a_folder_started_again_keeps_its_row_and_its_first_size() {
        let (_dir, mut store) = open();
        let folder = WorkspaceId::random();
        let id = store.start_cleanup(folder, NOW, &cleaned()).unwrap();
        store.measure_cleanup(id, 100).unwrap();
        store.fail_cleanup(id, "Permission denied").unwrap();
        let later = Cleaned {
            kind: "unknown",
            reason: "left by an earlier run",
            ..cleaned()
        };

        assert_eq!(store.start_cleanup(folder, NOW + 9, &later).unwrap(), id);
        store.measure_cleanup(id, 7).unwrap();

        let row = only(store.open_cleanups().unwrap());
        assert_eq!(row.state, CleanupState::Failed);
        assert_eq!((row.at, row.bytes, row.tries), (NOW, Some(100), 1));
        assert_eq!(row.error.as_deref(), Some("Permission denied"));
        assert_eq!((&*row.kind, &*row.reason), ("worktree", "archived by hand"));
    }

    #[test]
    fn each_failed_try_is_counted_with_the_last_error() {
        let (_dir, mut store) = open();
        let id = started(&mut store, NOW);
        store.fail_cleanup(id, "Permission denied").unwrap();
        store.fail_cleanup(id, "Is a mount point").unwrap();
        let row = only(store.open_cleanups().unwrap());
        assert_eq!((row.state, row.tries), (CleanupState::Failed, 2));
        assert_eq!(row.error.as_deref(), Some("Is a mount point"));
        assert_eq!(row.ended, None);
    }

    #[test]
    fn a_lost_row_is_done_without_a_size_and_a_done_row_is_not_lost() {
        let (_dir, mut store) = open();
        let gone = started(&mut store, NOW);
        store.measure_cleanup(gone, 100).unwrap();
        let done = ended(&mut store, NOW, Some(200));

        store.lose_cleanup(gone, NOW + 60).unwrap();
        store.lose_cleanup(done, NOW + 60).unwrap();

        let rows = store.done_cleanups(None).unwrap();
        assert_eq!(ids(&rows), [done, gone]);
        assert_eq!((rows[0].ended, rows[0].bytes), (Some(NOW), Some(200)));
        assert_eq!((rows[1].ended, rows[1].bytes), (Some(NOW + 60), None));
    }

    #[test]
    fn a_done_row_goes_90_days_after_it_ended_and_another_stays() {
        let (_dir, mut store) = open();
        let open = started(&mut store, NOW - 400 * DAY);
        let old = started(&mut store, NOW - 400 * DAY);
        store.finish_cleanup(old, NOW - 90 * DAY).unwrap();
        let kept = started(&mut store, NOW - 400 * DAY);
        store.finish_cleanup(kept, NOW - 90 * DAY + 1).unwrap();

        store.forget_cleanups(NOW).unwrap();

        assert_eq!(ids(&store.open_cleanups().unwrap()), [open]);
        assert_eq!(ids(&store.done_cleanups(None).unwrap()), [kept]);
    }

    #[test]
    fn a_row_number_is_never_used_again() {
        let (_dir, mut store) = open();
        let gone = ended(&mut store, NOW - 91 * DAY, None);
        store.forget_cleanups(NOW).unwrap();
        assert_eq!(store.done_cleanups(None).unwrap(), Vec::new());
        assert!(started(&mut store, NOW) > gone);
    }

    #[test]
    fn done_rows_come_newest_number_first_a_hundred_at_a_time() {
        let (_dir, mut store) = open();
        let mut all: Vec<i64> = (0..205)
            .map(|n| ended(&mut store, NOW - n * 60, None))
            .collect();
        let waiting = started(&mut store, NOW);
        all.reverse();

        let first = ids(&store.done_cleanups(None).unwrap());
        let next = ids(&store.done_cleanups(first.last().copied()).unwrap());
        let last = ids(&store.done_cleanups(next.last().copied()).unwrap());

        assert_eq!(first, all[..100]);
        assert_eq!(next, all[100..200]);
        assert_eq!(last, all[200..]);
        assert_eq!(ids(&store.open_cleanups().unwrap()), [waiting]);
    }

    #[test]
    fn rows_not_done_come_newest_number_first_whatever_their_time() {
        let (_dir, mut store) = open();
        let one = started(&mut store, NOW);
        let two = started(&mut store, NOW - DAY);
        store.fail_cleanup(one, "Permission denied").unwrap();
        ended(&mut store, NOW, None);
        assert_eq!(ids(&store.open_cleanups().unwrap()), [two, one]);
    }

    #[test]
    fn the_bytes_freed_are_of_rows_done_in_the_last_7_days() {
        let (_dir, mut store) = open();
        assert_eq!(store.cleanup_bytes_freed(NOW).unwrap(), 0);
        ended(&mut store, NOW - 7 * DAY, Some(1));
        ended(&mut store, NOW - 7 * DAY + 1, Some(20));
        ended(&mut store, NOW, Some(300));
        ended(&mut store, NOW, None);
        let waiting = started(&mut store, NOW);
        store.measure_cleanup(waiting, 4000).unwrap();
        assert_eq!(store.cleanup_bytes_freed(NOW).unwrap(), 320);
    }

    #[test]
    fn rows_not_done_after_three_tries_are_counted() {
        let (_dir, mut store) = open();
        for tries in [0, 2, 3, 4] {
            let id = started(&mut store, NOW);
            for _ in 0..tries {
                store.fail_cleanup(id, "Permission denied").unwrap();
            }
        }
        let id = started(&mut store, NOW);
        for _ in 0..3 {
            store.fail_cleanup(id, "Permission denied").unwrap();
        }
        store.finish_cleanup(id, NOW).unwrap();
        assert_eq!(store.stuck_cleanups().unwrap(), 2);
        assert_eq!(only(store.done_cleanups(None).unwrap()).tries, 3);
    }

    #[test]
    fn the_log_never_moves_the_fleets_revision() {
        let (_dir, mut store) = open();
        let before = store.fleet_revision().unwrap();
        ended(&mut store, NOW, Some(1));
        assert_eq!(store.fleet_revision().unwrap(), before);
    }

    #[test]
    fn the_log_orders_only_by_row_number() {
        let source = include_str!("cleanups.rs");
        let orders: Vec<&str> = source
            .split("ORDER BY ")
            .skip(1)
            .map(|rest| rest.split_whitespace().next().unwrap())
            .collect();
        assert!(!orders.is_empty());
        assert!(orders.iter().all(|column| *column == "id"), "{orders:?}");
    }
}

mod open_cleanup_reads {
    use super::{open, plan};
    use crate::store::cleanups::{OPEN_CLEANUP_OF_FOLDER, OPEN_CLEANUPS, STUCK_CLEANUPS};

    #[test]
    fn each_open_cleanup_read_uses_the_open_cleanups_index() {
        let (_dir, store) = open();
        for sql in [STUCK_CLEANUPS, OPEN_CLEANUPS, OPEN_CLEANUP_OF_FOLDER] {
            let steps = plan(&store, sql);
            assert!(
                steps
                    .iter()
                    .any(|step| step.contains(" cleanups ")
                        && step.contains("INDEX cleanups_open")),
                "{sql}: {steps:?}"
            );
            assert!(
                !steps.iter().any(|step| step.contains("TEMP B-TREE")),
                "{sql}: {steps:?}"
            );
        }
    }
}

mod host_session_reads {
    use foundry_proto::factory::{
        FactoryBody, FactoryRecord, HostSession, Keyboard, ManualWorkspace, Power, SessionSteps,
        SessionTask,
    };
    use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
    use foundry_proto::state::SessionState;

    use super::open;
    use crate::store::{Applied, Store};

    pub(super) fn session(
        id: SessionId,
        generation: u64,
        owner: MachineId,
        offset: u64,
    ) -> HostSession {
        HostSession {
            session: id,
            generation,
            owner,
            workspace: WorkspaceId(uuid::Uuid::from_u128(7)),
            project: ProjectId(uuid::Uuid::from_u128(8)),
            task: SessionTask::Manual,
            state: SessionState::Working,
            since: None,
            offset,
            prompts: 1,
            steps: SessionSteps::default(),
            sent: None,
            acted: None,
            keyboard: Keyboard::Factory,
            open: None,
            power: Power::Running,
            pane: None,
            stop_pending: false,
            prompt_unconfirmed: false,
            fresh_resume: false,
            failure: None,
            attempts: Default::default(),
        }
    }

    pub(super) fn manual(id: WorkspaceId, owner: MachineId) -> ManualWorkspace {
        ManualWorkspace {
            workspace: id,
            owner,
            vims_id: Some("wsp_7".into()),
            name: "foundry-manual-ab12".into(),
            project: ProjectId(uuid::Uuid::from_u128(8)),
            branch: "tom/relay-check".into(),
            source: "tpl_foundry@sha256:aa".into(),
            vcpu: Some(4),
            power: Power::Asleep,
            created: None,
            setup_failed: false,
            removal_asked: false,
            removed: false,
        }
    }

    pub(super) fn store_as(store: &mut Store, owner: MachineId, version: u64, body: FactoryBody) {
        let record = FactoryRecord {
            owner,
            version,
            body,
        };
        assert_eq!(
            store.apply_factory(&record, owner).unwrap(),
            Applied::Stored
        );
    }

    #[test]
    fn the_newest_host_session_is_its_highest_generation_by_number_whichever_machine_wrote_it() {
        let (_dir, mut store) = open();
        let (a, b) = (MachineId::random(), MachineId::random());
        let id = SessionId(uuid::Uuid::from_u128(1));
        let other = SessionId(uuid::Uuid::from_u128(2));
        store_as(
            &mut store,
            a,
            1,
            FactoryBody::HostSession(session(id, 9, a, 1)),
        );
        store_as(
            &mut store,
            b,
            1,
            FactoryBody::HostSession(session(id, 10, b, 2)),
        );
        store_as(
            &mut store,
            a,
            2,
            FactoryBody::HostSession(session(id, 9, a, 3)),
        );
        store_as(
            &mut store,
            a,
            3,
            FactoryBody::HostSession(session(other, 11, a, 4)),
        );
        assert_eq!(
            store.newest_host_session(id).unwrap(),
            Some(session(id, 10, b, 2))
        );
        store_as(
            &mut store,
            b,
            2,
            FactoryBody::HostSession(session(id, 10, b, 5)),
        );
        assert_eq!(
            store.newest_host_session(id).unwrap(),
            Some(session(id, 10, b, 5))
        );
        assert_eq!(
            store
                .newest_host_session(SessionId(uuid::Uuid::from_u128(3)))
                .unwrap(),
            None
        );
    }

    #[test]
    fn one_generation_written_by_two_machines_reads_as_the_lower_machines() {
        let (_dir, mut store) = open();
        let (low, high) = (
            MachineId(uuid::Uuid::from_u128(1)),
            MachineId(uuid::Uuid::from_u128(2)),
        );
        let id = SessionId(uuid::Uuid::from_u128(1));
        store_as(
            &mut store,
            high,
            1,
            FactoryBody::HostSession(session(id, 5, high, 1)),
        );
        store_as(
            &mut store,
            low,
            1,
            FactoryBody::HostSession(session(id, 5, low, 2)),
        );
        assert_eq!(
            store.newest_host_session(id).unwrap(),
            Some(session(id, 5, low, 2))
        );
        assert_eq!(store.host_sessions().unwrap(), [session(id, 5, low, 2)]);
    }

    #[test]
    fn host_sessions_reads_the_newest_generation_of_each_session_once() {
        let (_dir, mut store) = open();
        let (a, b) = (MachineId::random(), MachineId::random());
        let first = SessionId(uuid::Uuid::from_u128(1));
        let second = SessionId(uuid::Uuid::from_u128(2));
        store_as(
            &mut store,
            a,
            1,
            FactoryBody::HostSession(session(first, 2, a, 1)),
        );
        store_as(
            &mut store,
            b,
            1,
            FactoryBody::HostSession(session(first, 3, b, 2)),
        );
        store_as(
            &mut store,
            a,
            2,
            FactoryBody::HostSession(session(second, 1, a, 3)),
        );
        store_as(
            &mut store,
            a,
            3,
            FactoryBody::ManualWorkspace(manual(WorkspaceId(uuid::Uuid::from_u128(5)), a)),
        );
        assert_eq!(
            store.host_sessions().unwrap(),
            [session(first, 3, b, 2), session(second, 1, a, 3)]
        );
    }

    #[test]
    fn an_older_generation_this_build_cannot_read_does_not_stop_the_newest_being_read() {
        let (_dir, mut store) = open();
        let a = MachineId::random();
        let id = SessionId(uuid::Uuid::from_u128(1));
        store_as(
            &mut store,
            a,
            1,
            FactoryBody::HostSession(session(id, 1, a, 1)),
        );
        store_as(
            &mut store,
            a,
            2,
            FactoryBody::HostSession(session(id, 2, a, 2)),
        );
        store
            .db
            .conn()
            .execute(
                "UPDATE factory_records SET record = 'not json' \
                 WHERE kind = 'host_session' AND version = 1",
                [],
            )
            .unwrap();
        assert_eq!(
            store.newest_host_session(id).unwrap(),
            Some(session(id, 2, a, 2))
        );
        assert_eq!(store.host_sessions().unwrap(), [session(id, 2, a, 2)]);
    }

    #[test]
    fn manual_workspaces_reads_every_host_workspace_and_nothing_else() {
        let (_dir, mut store) = open();
        let (a, b) = (MachineId::random(), MachineId::random());
        let first = manual(WorkspaceId(uuid::Uuid::from_u128(1)), b);
        let second = manual(WorkspaceId(uuid::Uuid::from_u128(2)), a);
        store_as(
            &mut store,
            a,
            1,
            FactoryBody::ManualWorkspace(second.clone()),
        );
        store_as(
            &mut store,
            b,
            1,
            FactoryBody::ManualWorkspace(first.clone()),
        );
        store_as(
            &mut store,
            a,
            2,
            FactoryBody::HostSession(session(SessionId(uuid::Uuid::from_u128(3)), 1, a, 1)),
        );
        assert_eq!(store.manual_workspaces().unwrap(), [first, second]);
        assert!(open().1.manual_workspaces().unwrap().is_empty());
        assert!(open().1.host_sessions().unwrap().is_empty());
    }

    #[test]
    fn a_host_session_or_host_workspace_from_a_machine_that_does_not_own_it_is_refused() {
        let (_dir, mut store) = open();
        let (owner, relay) = (MachineId::random(), MachineId::random());
        let id = SessionId(uuid::Uuid::from_u128(1));
        for body in [
            FactoryBody::HostSession(session(id, 1, owner, 1)),
            FactoryBody::ManualWorkspace(manual(WorkspaceId(uuid::Uuid::from_u128(2)), owner)),
        ] {
            let record = FactoryRecord {
                owner,
                version: 1,
                body,
            };
            assert_eq!(
                store.apply_factory(&record, relay).unwrap(),
                Applied::NotOwner
            );
        }
        assert_eq!(store.newest_host_session(id).unwrap(), None);
        assert!(store.manual_workspaces().unwrap().is_empty());
    }
}

mod live_manual_host_sessions {
    use foundry_proto::factory::{FactoryBody, HostSession, SessionTask};
    use foundry_proto::ids::{MachineId, SessionId};
    use foundry_proto::state::SessionState;

    use super::host_session_reads::{session, store_as};
    use super::{open, run_id, turn_body};
    use crate::store::{Store, StoreError};

    fn sid(n: u128) -> SessionId {
        SessionId(uuid::Uuid::from_u128(n))
    }

    fn ended(mut host: HostSession, state: SessionState) -> HostSession {
        host.state = state;
        host
    }

    fn filtered(store: &Store, me: MachineId) -> Vec<HostSession> {
        store
            .host_sessions()
            .unwrap()
            .into_iter()
            .filter(|host| {
                host.owner == me
                    && host.task == SessionTask::Manual
                    && !matches!(host.state, SessionState::Finished | SessionState::Failed)
            })
            .collect()
    }

    #[test]
    fn only_the_newest_record_of_a_live_manual_session_this_machine_owns_is_read() {
        let (_dir, mut store) = open();
        let (me, other) = (
            MachineId(uuid::Uuid::from_u128(1)),
            MachineId(uuid::Uuid::from_u128(2)),
        );
        let mut factory = session(sid(5), 1, me, 1);
        factory.task = SessionTask::Factory {
            run: run_id("acme/widgets", 7, 1),
        };
        let bodies = [
            (me, session(sid(1), 1, me, 1)),
            (me, session(sid(1), 2, me, 2)),
            (me, ended(session(sid(2), 1, me, 3), SessionState::Finished)),
            (me, ended(session(sid(3), 1, me, 4), SessionState::Failed)),
            (other, session(sid(4), 1, other, 5)),
            (me, factory),
            (me, ended(session(sid(6), 1, me, 6), SessionState::Idle)),
        ];
        for (version, (owner, body)) in (1..).zip(bodies) {
            store_as(&mut store, owner, version, FactoryBody::HostSession(body));
        }
        let read = store.live_manual_host_sessions(me).unwrap();
        assert_eq!(
            read,
            [
                session(sid(1), 2, me, 2),
                ended(session(sid(6), 1, me, 6), SessionState::Idle)
            ]
        );
        assert_eq!(read, filtered(&store, me));
        assert_eq!(
            store.live_manual_host_sessions(other).unwrap(),
            [session(sid(4), 1, other, 5)]
        );
    }

    #[test]
    fn a_session_whose_newest_generation_ended_or_is_another_machines_is_left_out() {
        let (_dir, mut store) = open();
        let (low, me, high) = (
            MachineId(uuid::Uuid::from_u128(1)),
            MachineId(uuid::Uuid::from_u128(2)),
            MachineId(uuid::Uuid::from_u128(3)),
        );
        let bodies = [
            (me, session(sid(1), 1, me, 1)),
            (me, ended(session(sid(1), 2, me, 2), SessionState::Finished)),
            (me, session(sid(2), 1, me, 3)),
            (high, session(sid(2), 2, high, 4)),
            (me, session(sid(3), 4, me, 5)),
            (low, session(sid(3), 4, low, 6)),
            (me, session(sid(4), 4, me, 7)),
            (high, session(sid(4), 4, high, 8)),
        ];
        for (version, (owner, body)) in (1..).zip(bodies) {
            store_as(&mut store, owner, version, FactoryBody::HostSession(body));
        }
        let read = store.live_manual_host_sessions(me).unwrap();
        assert_eq!(read, [session(sid(4), 4, me, 7)]);
        assert_eq!(read, filtered(&store, me));
    }

    #[test]
    fn a_record_another_machine_or_an_older_generation_holds_is_not_decoded() {
        let (_dir, mut store) = open();
        let (me, other) = (MachineId::random(), MachineId::random());
        store_as(
            &mut store,
            me,
            1,
            FactoryBody::HostSession(session(sid(1), 1, me, 1)),
        );
        store_as(
            &mut store,
            me,
            2,
            FactoryBody::HostSession(session(sid(1), 2, me, 2)),
        );
        store_as(
            &mut store,
            other,
            1,
            FactoryBody::HostSession(session(sid(2), 1, other, 3)),
        );
        store
            .db
            .conn()
            .execute(
                "UPDATE factory_records SET record = 'not json' \
                 WHERE kind = 'host_session' AND (owner = ?1 OR version = 1)",
                [other.to_string()],
            )
            .unwrap();
        assert!(store.host_sessions().is_err());
        assert_eq!(
            store.live_manual_host_sessions(me).unwrap(),
            [session(sid(1), 2, me, 2)]
        );
    }

    #[test]
    fn a_record_of_another_kind_keyed_under_the_same_session_is_not_taken_for_a_generation() {
        let (_dir, mut store) = open();
        let me = MachineId::random();
        store_as(
            &mut store,
            me,
            1,
            FactoryBody::HostSession(session(sid(1), 1, me, 1)),
        );
        store_as(&mut store, me, 2, FactoryBody::Turn(turn_body(sid(1), 1)));
        assert_eq!(
            store.live_manual_host_sessions(me).unwrap(),
            [session(sid(1), 1, me, 1)]
        );
    }

    #[test]
    fn another_machines_row_whose_owner_cell_is_not_text_does_not_stop_the_read() {
        let (_dir, mut store) = open();
        let (me, other) = (MachineId::random(), MachineId::random());
        store_as(
            &mut store,
            me,
            1,
            FactoryBody::HostSession(session(sid(1), 1, me, 1)),
        );
        store_as(
            &mut store,
            other,
            1,
            FactoryBody::HostSession(session(sid(2), 1, other, 2)),
        );
        store
            .db
            .conn()
            .execute(
                "UPDATE factory_records SET owner = X'ff' WHERE owner = ?1",
                [other.to_string()],
            )
            .unwrap();
        assert_eq!(
            store.live_manual_host_sessions(me).unwrap(),
            [session(sid(1), 1, me, 1)]
        );
    }

    #[test]
    fn a_newest_record_of_this_machines_with_a_task_this_build_does_not_know_is_left_out() {
        let (_dir, mut store) = open();
        let me = MachineId::random();
        for (version, id) in [(1, sid(1)), (2, sid(2))] {
            store_as(
                &mut store,
                me,
                version,
                FactoryBody::HostSession(session(id, 1, me, version)),
            );
        }
        store
            .db
            .conn()
            .execute(
                "UPDATE factory_records \
                 SET record = json_set(record, '$.body.task.kind', 'later') \
                 WHERE kind = 'host_session' AND version = 1",
                [],
            )
            .unwrap();
        assert_eq!(
            store.live_manual_host_sessions(me).unwrap(),
            [session(sid(2), 1, me, 2)]
        );
    }

    #[test]
    fn a_newest_record_of_this_machines_that_cannot_be_read_is_an_error() {
        let (_dir, mut store) = open();
        let me = MachineId::random();
        store_as(
            &mut store,
            me,
            1,
            FactoryBody::HostSession(session(sid(1), 1, me, 1)),
        );
        store
            .db
            .conn()
            .execute(
                "UPDATE factory_records SET record = 'not json' WHERE kind = 'host_session'",
                [],
            )
            .unwrap();
        assert!(matches!(
            store.live_manual_host_sessions(me),
            Err(StoreError::Json(_))
        ));
    }
}

mod relay_reads_by_key {
    use foundry_proto::factory::{FactoryBody, ManualWorkspace};
    use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
    use rusqlite::params;

    use super::host_session_reads::{manual, session, store_as};
    use super::{open, status};
    use crate::store::StoreError;
    use crate::store::factory::relay_read;
    use crate::test_log::Logged;

    fn unreadable(store: &super::Store, kind: &str, id: &str) {
        store
            .db
            .conn()
            .execute(
                "UPDATE factory_records SET record = '{}' WHERE kind = ?1 AND id = ?2",
                params![kind, id],
            )
            .unwrap();
    }

    #[test]
    fn relay_versions_gives_the_highest_relay_version_per_owner_and_no_other_kind() {
        let (_dir, mut store) = open();
        let (a, b, c) = (
            MachineId::random(),
            MachineId::random(),
            MachineId::random(),
        );
        store_as(
            &mut store,
            a,
            1,
            FactoryBody::HostSession(session(SessionId::random(), 1, a, 1)),
        );
        store_as(
            &mut store,
            a,
            2,
            FactoryBody::ManualWorkspace(manual(WorkspaceId::random(), a)),
        );
        store
            .apply_factory(&status(a, 3, ProjectId::random(), 1, 1), a)
            .unwrap();
        store_as(
            &mut store,
            b,
            4,
            FactoryBody::ManualWorkspace(manual(WorkspaceId::random(), b)),
        );
        store
            .apply_factory(&status(c, 1, ProjectId::random(), 1, 1), c)
            .unwrap();
        assert_eq!(store.relay_versions().unwrap(), [(a, 2), (b, 4)].into());
        assert_eq!(store.factory_versions().unwrap()[&a], 3);
        assert!(open().1.relay_versions().unwrap().is_empty());
    }

    #[test]
    fn relay_versions_leaves_out_an_owner_spelt_otherwise_than_this_build_writes() {
        let (_dir, mut store) = open();
        let (a, b) = (MachineId::random(), MachineId::random());
        store_as(
            &mut store,
            a,
            1,
            FactoryBody::ManualWorkspace(manual(WorkspaceId::random(), a)),
        );
        store_as(
            &mut store,
            b,
            1,
            FactoryBody::ManualWorkspace(manual(WorkspaceId::random(), b)),
        );
        store
            .db
            .conn()
            .execute(
                "UPDATE factory_records SET owner = ?1 WHERE owner = ?2",
                params![b.to_string().to_uppercase(), b.to_string()],
            )
            .unwrap();
        assert_eq!(store.relay_versions().unwrap(), [(a, 1)].into());
    }

    #[test]
    fn manual_workspace_gives_one_workspace_by_its_id_and_none_for_an_id_not_held() {
        let (_dir, mut store) = open();
        let (a, b) = (MachineId::random(), MachineId::random());
        let id = WorkspaceId(uuid::Uuid::from_u128(1));
        let other = WorkspaceId(uuid::Uuid::from_u128(2));
        store_as(
            &mut store,
            a,
            1,
            FactoryBody::ManualWorkspace(manual(id, a)),
        );
        store_as(
            &mut store,
            b,
            1,
            FactoryBody::ManualWorkspace(manual(other, b)),
        );
        store_as(
            &mut store,
            a,
            2,
            FactoryBody::HostSession(session(SessionId(id.0), 1, a, 1)),
        );
        assert_eq!(store.manual_workspace(id).unwrap(), Some(manual(id, a)));
        assert_eq!(
            store.manual_workspace(other).unwrap(),
            Some(manual(other, b))
        );
        assert_eq!(
            store
                .manual_workspace(WorkspaceId(uuid::Uuid::from_u128(3)))
                .unwrap(),
            None
        );
    }

    #[test]
    fn manual_workspace_held_from_two_owners_reads_as_the_lower_owners_as_the_list_orders_it() {
        let (_dir, mut store) = open();
        let (low, high) = (
            MachineId(uuid::Uuid::from_u128(1)),
            MachineId(uuid::Uuid::from_u128(2)),
        );
        let id = WorkspaceId(uuid::Uuid::from_u128(1));
        store_as(
            &mut store,
            high,
            1,
            FactoryBody::ManualWorkspace(manual(id, high)),
        );
        store_as(
            &mut store,
            low,
            1,
            FactoryBody::ManualWorkspace(manual(id, low)),
        );
        assert_eq!(store.manual_workspace(id).unwrap(), Some(manual(id, low)));
        assert_eq!(store.manual_workspaces().unwrap()[0], manual(id, low));
    }

    #[test]
    fn manual_workspace_is_not_stopped_by_another_workspaces_row_it_cannot_read() {
        let (_dir, mut store) = open();
        let a = MachineId::random();
        let id = WorkspaceId(uuid::Uuid::from_u128(1));
        let other = WorkspaceId(uuid::Uuid::from_u128(2));
        store_as(
            &mut store,
            a,
            1,
            FactoryBody::ManualWorkspace(manual(id, a)),
        );
        store_as(
            &mut store,
            a,
            2,
            FactoryBody::ManualWorkspace(manual(other, a)),
        );
        unreadable(&store, "host_workspace", &format!("{other}/{a}"));
        assert!(store.manual_workspaces().is_err());
        assert_eq!(store.manual_workspace(id).unwrap(), Some(manual(id, a)));
    }

    #[test]
    fn an_unreadable_manual_workspace_row_is_left_out_by_relay_read_with_a_warning_naming_the_caller()
     {
        let (_dir, mut store) = open();
        let a = MachineId::random();
        let id = WorkspaceId(uuid::Uuid::from_u128(1));
        store_as(
            &mut store,
            a,
            1,
            FactoryBody::ManualWorkspace(manual(id, a)),
        );
        unreadable(&store, "host_workspace", &format!("{id}/{a}"));
        assert!(matches!(
            store.manual_workspace(id),
            Err(StoreError::Json(_))
        ));
        let logged = Logged::default();
        let read: Option<Option<ManualWorkspace>> = {
            let _capture = logged.capture();
            relay_read("carry", store.manual_workspace(id)).unwrap()
        };
        assert_eq!(read, None);
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("carry: a relay record this build cannot read is left out"),
            "{warnings:?}"
        );
        assert!(!warnings[0].contains("api:"), "{warnings:?}");
    }

    #[test]
    fn relay_read_names_each_caller_and_passes_a_readable_read_and_other_errors_through() {
        let logged = Logged::default();
        {
            let _capture = logged.capture();
            for caller in ["carry", "events", "attention"] {
                let unreadable: Result<(), StoreError> =
                    Err(serde_json::from_str::<u8>("x").unwrap_err().into());
                assert!(relay_read(caller, unreadable).unwrap().is_none());
            }
            assert_eq!(relay_read("events", Ok(7)).unwrap(), Some(7));
            let failed: Result<(), StoreError> = Err(rusqlite::Error::InvalidQuery.into());
            assert!(matches!(
                relay_read("events", failed),
                Err(StoreError::Sqlite(_))
            ));
        }
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        for (warning, caller) in warnings.iter().zip(["carry", "events", "attention"]) {
            assert!(
                warning.contains(&format!("{caller}: a relay record this build cannot read")),
                "{warnings:?}"
            );
        }
    }
}

mod protocol_across_restart {
    use super::*;

    #[test]
    fn no_link_is_noted_on_a_new_store() {
        let (_dir, store) = open();
        assert!(store.last_links().unwrap().is_empty());
    }

    #[test]
    fn the_links_noted_are_read_back_by_peer() {
        let (_dir, mut store) = open();
        let (a, b) = (MachineId::random(), MachineId::random());
        store.note_factory_link(a, 13).unwrap();
        store.note_factory_link(b, 9).unwrap();
        store.factory_caught_up(b, 9).unwrap();
        let links = store.last_links().unwrap();
        assert_eq!(links.len(), 2);
        assert_eq!(links[&a], 13);
        assert_eq!(links[&b], 9);
    }

    #[test]
    fn a_later_lower_link_replaces_a_higher_one() {
        let (_dir, mut store) = open();
        let peer = MachineId::random();
        store.note_factory_link(peer, 13).unwrap();
        store.note_factory_link(peer, 12).unwrap();
        assert_eq!(store.last_links().unwrap()[&peer], 12);
    }

    #[test]
    fn a_link_noted_survives_a_reopen() {
        let (dir, mut store) = open();
        let peer = MachineId::random();
        store.note_factory_link(peer, 13).unwrap();
        drop(store);
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        assert_eq!(store.last_links().unwrap()[&peer], 13);
    }

    #[test]
    fn a_damaged_row_is_read_as_zero_and_the_others_still_load() {
        let (_dir, mut store) = open();
        let (good, damaged) = (MachineId::random(), MachineId::random());
        store.note_factory_link(good, 13).unwrap();
        store.note_factory_link(damaged, 13).unwrap();
        store
            .db
            .conn()
            .execute(
                "UPDATE factory_catch_up SET spoke = 70000 WHERE peer = ?1",
                [damaged.to_string()],
            )
            .unwrap();
        store
            .db
            .conn()
            .execute(
                "INSERT INTO factory_catch_up (peer, spoke) VALUES ('not an id', 5)",
                [],
            )
            .unwrap();
        let links = store.last_links().unwrap();
        assert_eq!(links.len(), 2);
        assert_eq!(links[&good], 13);
        assert_eq!(links[&damaged], 0);
    }

    #[test]
    fn a_peer_spelt_otherwise_than_this_build_writes_is_not_read() {
        let (_dir, mut store) = open();
        let (good, otherwise) = (MachineId::random(), MachineId::random());
        store.note_factory_link(good, 13).unwrap();
        store
            .db
            .conn()
            .execute(
                "INSERT INTO factory_catch_up (peer, spoke) VALUES (?1, 12)",
                [otherwise.to_string().to_uppercase()],
            )
            .unwrap();
        let links = store.last_links().unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[&good], 13);
    }
}

mod failed_fence_rank {
    use foundry_proto::factory::{FactoryBody, HostSession};
    use foundry_proto::ids::{MachineId, SessionId};
    use foundry_proto::state::SessionState;

    use super::host_session_reads::{session, store_as};
    use super::open;

    fn failed(id: SessionId, generation: u64, owner: MachineId) -> HostSession {
        HostSession {
            state: SessionState::Failed,
            failure: Some("flock: no space left on device".into()),
            offset: 0,
            prompts: 0,
            ..session(id, generation, owner, 0)
        }
    }

    #[test]
    fn one_generation_written_by_two_machines_where_the_lower_failed_reads_as_the_others() {
        let (low, high) = (
            MachineId(uuid::Uuid::from_u128(1)),
            MachineId(uuid::Uuid::from_u128(2)),
        );
        let id = SessionId(uuid::Uuid::from_u128(1));
        let live = session(id, 5, high, 3);
        for low_first in [true, false] {
            let (_dir, mut store) = open();
            let writes = [
                (low, FactoryBody::HostSession(failed(id, 5, low))),
                (high, FactoryBody::HostSession(live.clone())),
            ];
            let order: Vec<_> = if low_first {
                writes.into_iter().collect()
            } else {
                writes.into_iter().rev().collect()
            };
            for (owner, body) in order {
                store_as(&mut store, owner, 1, body);
            }
            assert_eq!(store.newest_host_session(id).unwrap(), Some(live.clone()));
            assert_eq!(store.host_sessions().unwrap(), std::slice::from_ref(&live));
        }
    }

    #[test]
    fn one_generation_failed_on_two_machines_reads_as_the_lower_machines() {
        let (_dir, mut store) = open();
        let (low, high) = (
            MachineId(uuid::Uuid::from_u128(1)),
            MachineId(uuid::Uuid::from_u128(2)),
        );
        let id = SessionId(uuid::Uuid::from_u128(1));
        store_as(
            &mut store,
            low,
            1,
            FactoryBody::HostSession(failed(id, 5, low)),
        );
        store_as(
            &mut store,
            high,
            1,
            FactoryBody::HostSession(failed(id, 5, high)),
        );
        assert_eq!(
            store.newest_host_session(id).unwrap(),
            Some(failed(id, 5, low))
        );
        assert_eq!(store.host_sessions().unwrap(), [failed(id, 5, low)]);
    }

    #[test]
    fn a_failed_record_of_a_newer_generation_still_outranks_a_live_one_below_it() {
        let (_dir, mut store) = open();
        let (low, high) = (
            MachineId(uuid::Uuid::from_u128(1)),
            MachineId(uuid::Uuid::from_u128(2)),
        );
        let id = SessionId(uuid::Uuid::from_u128(1));
        store_as(
            &mut store,
            low,
            1,
            FactoryBody::HostSession(session(id, 5, low, 3)),
        );
        store_as(
            &mut store,
            high,
            1,
            FactoryBody::HostSession(failed(id, 6, high)),
        );
        assert_eq!(
            store.newest_host_session(id).unwrap(),
            Some(failed(id, 6, high))
        );
        assert_eq!(store.host_sessions().unwrap(), [failed(id, 6, high)]);
    }

    #[test]
    fn a_generation_whose_every_record_is_skipped_reads_as_the_generation_below_it() {
        let (_dir, mut store) = open();
        let (low, high) = (
            MachineId(uuid::Uuid::from_u128(1)),
            MachineId(uuid::Uuid::from_u128(2)),
        );
        let id = SessionId(uuid::Uuid::from_u128(1));
        let below = session(id, 5, low, 3);
        store_as(&mut store, low, 1, FactoryBody::HostSession(below.clone()));
        store_as(
            &mut store,
            high,
            1,
            FactoryBody::HostSession(failed(id, 6, high)),
        );

        let read = store
            .newest_host_session_generation(id, |host| host.failure.is_some())
            .unwrap();

        assert_eq!(read, [below]);
    }
}

mod perf_indexes {
    use super::*;
    use crate::usage;

    fn plan(store: &Store, sql: &str) -> String {
        let mut stmt = store
            .db
            .conn()
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap();
        let unbound = vec![rusqlite::types::Null; stmt.parameter_count()];
        let rows = stmt
            .query_map(rusqlite::params_from_iter(unbound), |row| {
                row.get::<_, String>(3)
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        rows.join("\n")
    }

    #[test]
    fn hot_store_queries_use_dedicated_indexes() {
        let (_dir, store) = open();

        let relay = plan(&store, factory::RELAY_VERSIONS);
        assert!(
            relay.contains("factory_records_relay_by_owner") && !relay.contains("TEMP B-TREE"),
            "relay_versions plan: {relay}"
        );

        let has_event = plan(&store, factory::HAS_EVENT);
        assert!(
            has_event.contains("factory_records_run_event_name"),
            "HAS_EVENT plan: {has_event}"
        );

        let live_ws = plan(&store, LIVE_WORKSPACES);
        assert!(
            live_ws.contains("records_live_workspaces") && !live_ws.contains("TEMP B-TREE"),
            "live_workspaces plan: {live_ws}"
        );

        let live_sess = plan(&store, LIVE_SESSION_COUNT);
        assert!(
            live_sess.contains("records_by_owner_kind"),
            "live_session_count plan: {live_sess}"
        );
    }

    #[test]
    fn the_directors_actions_on_an_issue_are_found_by_seeking_their_index() {
        let (_dir, store) = open();
        let plan = plan(&store, factory::DIRECTOR_ACTIONS_ON);
        assert!(
            plan.contains("SEARCH")
                && plan.contains("factory_records_director_act_issue (<expr>=? AND <expr>=?)"),
            "DIRECTOR_ACTIONS_ON plan: {plan}"
        );
    }

    #[test]
    fn the_changed_runs_are_found_by_seeking_their_index() {
        let (_dir, store) = open();
        let plan = plan(&store, factory::RUNS_CHANGED);
        let of_table: Vec<&str> = plan
            .lines()
            .filter(|step| step.contains("factory_records"))
            .collect();
        assert_eq!(of_table.len(), 2, "RUNS_CHANGED plan: {plan}");
        for (step, time) in of_table.iter().zip([">", "="]) {
            let seek = format!(
                "SEARCH factory_records USING INDEX factory_records_run_event_time \
                 (<expr>=? AND <expr>{time}?)"
            );
            assert_eq!(*step, seek, "RUNS_CHANGED plan: {plan}");
        }
        assert!(!plan.contains("TEMP B-TREE"), "RUNS_CHANGED plan: {plan}");
    }

    #[test]
    fn the_runs_that_joined_a_queue_are_found_by_seeking_their_index() {
        let (_dir, store) = open();
        assert_eq!(
            plan(&store, factory::RUNS_THAT_JOINED_A_QUEUE).trim(),
            "SEARCH factory_records USING INDEX factory_records_queue_joined \
             (id>? AND id<?)"
        );
    }

    fn assert_answers_as_the_rows(store: &Store, now: i64) {
        for days in [1u32, 7, 30, 90] {
            let from = usage::range_from(days, now).unwrap();
            let want = usage::buckets(days, &store.usage_since(from).unwrap(), now).unwrap();
            let got =
                usage::from_rollup(days, store.usage_rollup(from, now).unwrap(), now).unwrap();
            assert_eq!(
                (got.bucket_seconds, got.from, got.to, got.points.len()),
                (want.bucket_seconds, want.from, want.to, want.points.len()),
                "{days} days"
            );
            for (g, w) in got.points.iter().zip(&want.points) {
                assert_eq!((g.at, g.minutes), (w.at, w.minutes), "{days} days");
                assert!((g.cpu_mean - w.cpu_mean).abs() < 1e-9, "{days} days");
                assert_eq!(g.cpu_max, w.cpu_max, "{days} days");
                assert!((g.memory_mean - w.memory_mean).abs() < 1e-9, "{days} days");
                assert_eq!(g.memory_max, w.memory_max, "{days} days");
            }
        }
    }

    fn record_minutes(store: &mut Store, minutes: impl IntoIterator<Item = i64>) {
        for at in minutes {
            let n = at.div_euclid(60);
            store
                .record_usage(at, (n % 50) as f64, 30.0 + (n % 40) as f64)
                .unwrap();
        }
    }

    const NOW: i64 = 1_730_000_040;

    #[test]
    fn the_usage_rollup_answers_as_the_rows_do() {
        let (_dir, mut store) = open();
        record_minutes(&mut store, (0..360).map(|i| NOW - i * 60));
        assert_answers_as_the_rows(&store, NOW);
        assert_answers_as_the_rows(&store, NOW + 3_600);
        assert!(store.usage_rollup(NOW, NOW - 60).unwrap().is_empty());
        let unaligned = store.usage_rollup(NOW - 7_170, NOW).unwrap();
        assert_eq!(unaligned.iter().map(|(_, s)| s.minutes).sum::<u32>(), 120);
    }

    #[test]
    fn the_usage_rollup_keeps_up_with_rows_this_store_writes() {
        let (_dir, mut store) = open();
        record_minutes(&mut store, (0..120).map(|i| NOW - 3_600 - i * 60));
        assert_answers_as_the_rows(&store, NOW);
        let open_bucket = (NOW - 3_600).div_euclid(900) * 900;
        record_minutes(&mut store, (NOW - 3_540..open_bucket + 900).step_by(60));
        record_minutes(&mut store, (0..20).map(|i| NOW - 1_800 + i * 60));
        assert_answers_as_the_rows(&store, NOW + 1_800);
        record_minutes(&mut store, [NOW - 3 * 3_600 - 120]);
        assert_answers_as_the_rows(&store, NOW + 1_800);
        record_minutes(&mut store, [NOW - 1_800]);
        assert_answers_as_the_rows(&store, NOW + 1_800);
        store.forget_usage_before(NOW - 2 * 3_600).unwrap();
        assert_answers_as_the_rows(&store, NOW + 1_800);
    }

    #[test]
    fn forgetting_usage_keeps_the_rest_of_the_rollup() {
        let (_dir, mut store) = open();
        record_minutes(&mut store, (0..360).map(|i| NOW - i * 60));
        assert_answers_as_the_rows(&store, NOW);
        let aligned = (NOW - 4 * 3_600).div_euclid(900) * 900;
        for before in [aligned + 300, aligned + 900, NOW + 60] {
            store.forget_usage_before(before).unwrap();
            let kept = store
                .usage_rollup
                .borrow()
                .as_ref()
                .map(|rollup| rollup.sums.clone());
            assert_eq!(
                kept,
                Some(store.usage_sums(i64::MIN, i64::MAX).unwrap()),
                "before {before}"
            );
            assert_answers_as_the_rows(&store, NOW);
        }
    }

    #[test]
    fn the_usage_rollup_reads_rows_another_connection_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("foundry.db");
        let mut store = Store::open(&path).unwrap();
        record_minutes(&mut store, (0..60).map(|i| NOW - 7_200 - i * 60));
        assert_answers_as_the_rows(&store, NOW);
        let mut other = Store::open(&path).unwrap();
        record_minutes(&mut other, (0..30).map(|i| NOW - 5_400 - i * 60));
        other.forget_usage_before(NOW - 9_000).unwrap();
        assert_answers_as_the_rows(&store, NOW);
    }

    #[test]
    fn live_session_count_agrees_with_is_live_for_every_state() {
        let (_dir, mut store) = open();
        let me = MachineId::random();
        let states = [
            SessionState::Starting,
            SessionState::Working,
            SessionState::WaitingForYou,
            SessionState::Idle,
            SessionState::Finished,
            SessionState::Failed,
            SessionState::Stuck,
            SessionState::Unreachable,
        ];
        for state in states {
            match state {
                SessionState::Starting
                | SessionState::Working
                | SessionState::WaitingForYou
                | SessionState::Idle
                | SessionState::Finished
                | SessionState::Failed
                | SessionState::Stuck
                | SessionState::Unreachable => {}
            }
        }
        let mut version = 0;
        let mut want = 0;
        for state in states {
            for deleted in [false, true] {
                version += 1;
                let record = Record {
                    owner: me,
                    version,
                    deleted,
                    body: Session {
                        id: SessionId(uuid::Uuid::from_u128(u128::from(version))),
                        workspace: WorkspaceId(uuid::Uuid::from_u128(1)),
                        terminal: TerminalId(uuid::Uuid::from_u128(3)),
                        model: "opus".into(),
                        state,
                        ..Session::fixture()
                    },
                };
                want += u32::from(record.is_live());
                store.apply(&AnyRecord::Session(record), me).unwrap();
                assert_eq!(
                    store.live_session_count(me).unwrap(),
                    want,
                    "{state:?}, deleted {deleted}"
                );
            }
        }
    }
}

mod perf_store_changes {
    use super::*;

    fn in_each_journal(test: impl Fn(&TempDir, Store)) {
        for wal in [true, false] {
            let (dir, store) = open();
            if !wal {
                let journal: String = store
                    .db
                    .conn()
                    .pragma_update_and_check(None, "journal_mode", "DELETE", |row| row.get(0))
                    .unwrap();
                assert_eq!(journal, "delete");
            }
            test(&dir, store);
        }
    }

    #[test]
    fn store_changes_and_revision_track_local_and_external_writes() {
        in_each_journal(|dir, mut store| {
            let owner = MachineId::random();
            let mut rx = store.changes();
            let r0 = store.revision().unwrap();
            store.apply(&workspace(owner, 1), owner).unwrap();
            assert!(rx.has_changed().unwrap());
            rx.borrow_and_update();
            assert_ne!(store.revision().unwrap(), r0);

            store
                .apply_batch(&[workspace(owner, 2)], owner, |_| {})
                .unwrap();
            assert!(rx.has_changed().unwrap());
            rx.borrow_and_update();

            let f = turn_record(owner, 1, SessionId::random(), 1);
            store.apply_factory(&f, owner).unwrap();
            assert!(rx.has_changed().unwrap());
            rx.borrow_and_update();

            let f2 = turn_record(owner, 2, SessionId::random(), 2);
            store
                .apply_factory_batch(&[f2], owner, |_| {}, |_| {})
                .unwrap();
            assert!(rx.has_changed().unwrap());
            rx.borrow_and_update();

            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            store.apply_settings(settings).unwrap();
            assert!(rx.has_changed().unwrap());
            rx.borrow_and_update();
            let r2 = store.revision().unwrap();

            let ext = rusqlite::Connection::open(dir.path().join("foundry.db")).unwrap();
            ext.execute("UPDATE own_version SET version = version + 1", [])
                .unwrap();
            assert_ne!(store.revision().unwrap(), r2);
        });
    }

    #[test]
    fn a_write_across_tables_publishes_once() {
        in_each_journal(|_, mut store| {
            let mut rx = store.changes();
            let seen = *rx.borrow_and_update();
            let (count, _) = store.revision().unwrap();
            store
                .db
                .write(super::db::Touched::Local, |tx| {
                    tx.execute(
                        "INSERT INTO usage (at, cpu, memory) VALUES (60, 0.5, 0.5)",
                        [],
                    )?;
                    tx.execute("UPDATE own_version SET version = version + 1", [])?;
                    tx.execute("DELETE FROM usage", [])?;
                    Ok(())
                })
                .unwrap();
            assert_eq!(*rx.borrow_and_update(), seen + 1);
            assert_eq!(store.revision().unwrap().0, count + 1);
        });
    }

    #[test]
    fn a_batch_that_stores_records_and_then_fails_publishes_what_it_stored() {
        in_each_journal(|_, mut store| {
            let owner = MachineId::random();
            let mut rx = store.changes();
            rx.borrow_and_update();
            let (count, _) = store.revision().unwrap();

            let batch = [workspace(owner, 1), session(owner, u64::MAX)];
            assert!(store.apply_batch(&batch, owner, |_| {}).is_err());
            assert_eq!(store.since(owner, 0).unwrap(), vec![workspace(owner, 1)]);
            assert!(rx.has_changed().unwrap());
            rx.borrow_and_update();
            assert_eq!(store.revision().unwrap().0, count + 1);

            let sid = SessionId::random();
            let batch = [
                turn_record(owner, 1, sid, 1),
                turn_record(owner, u64::MAX, sid, 2),
            ];
            let mut stored = Vec::new();
            assert!(
                store
                    .apply_factory_batch(&batch, owner, |r| stored.push(r.version), |_| {})
                    .is_err()
            );
            assert_eq!(stored, [1]);
            assert!(rx.has_changed().unwrap());
            rx.borrow_and_update();
            assert_eq!(store.revision().unwrap().0, count + 2);

            assert!(
                store
                    .apply_batch(&[session(owner, u64::MAX)], owner, |_| {})
                    .is_err()
            );
            assert!(
                store
                    .apply_factory_batch(&batch[1..], owner, |_| {}, |_| {})
                    .is_err()
            );
            assert!(!rx.has_changed().unwrap());
            assert_eq!(store.revision().unwrap().0, count + 2);
        });
    }

    #[test]
    fn a_rolled_back_write_or_one_that_changes_nothing_publishes_nothing() {
        in_each_journal(|_, mut store| {
            let owner = MachineId::random();
            store.apply(&workspace(owner, 2), owner).unwrap();
            let mut rx = store.changes();
            rx.borrow_and_update();
            let before = store.revision().unwrap();
            let failed = store.db.write(super::db::Touched::Local, |tx| {
                tx.execute(
                    "INSERT INTO usage (at, cpu, memory) VALUES (60, 0.5, 0.5)",
                    [],
                )?;
                Err::<(), _>(StoreError::TooLarge {
                    what: "test",
                    value: 0,
                })
            });
            assert!(failed.is_err());
            assert!(store.usage_since(0).unwrap().is_empty());
            assert_eq!(
                store.apply(&workspace(owner, 1), owner).unwrap(),
                Applied::Stale
            );
            assert_eq!(store.revision().unwrap(), before);
            assert!(!rx.has_changed().unwrap());
        });
    }

    #[test]
    fn a_read_or_a_memo_given_a_statement_it_must_not_run_is_refused() {
        let (_dir, store) = open();
        assert!(store.db.read("SELECT at FROM usage").is_ok());
        for write in [
            "DELETE FROM usage RETURNING at",
            "INSERT INTO usage (at, cpu, memory) VALUES (1, 1, 1)",
            "UPDATE own_version SET version = version + 1 RETURNING version",
        ] {
            assert!(store.db.read(write).is_err(), "{write}");
        }
        assert!(
            store
                .db
                .memo("INSERT INTO usage (at, cpu, memory) VALUES (1, 1, 1)", [])
                .is_err()
        );
        assert!(store.usage_since(0).unwrap().is_empty());
    }

    #[test]
    fn reads_that_note_warnings_in_temp_tables_leave_the_revision_alone() {
        in_each_journal(|_, mut store| {
            let owner = MachineId::random();
            let mut body = serde_json::to_value(held_body(&["a"])).unwrap();
            body["logins"] = serde_json::json!("from a newer build");
            insert_unreadable_factory(&store, owner, 1, "machine_held", &owner.to_string(), body);
            store
                .db
                .conn()
                .execute(
                    "INSERT INTO factory_records (kind, id, owner, version, record)
                     VALUES ('run_event', 'x/unreadable/1', 'not a machine', 1, '{}')",
                    [],
                )
                .unwrap();
            let bad = foundry_proto::factory::HostRun {
                run: run_id("acme/gadgets", 8, 1),
                generation: 1,
                body: foundry_proto::factory::HostRunBody::Vims(Default::default()),
            };
            let mut run = serde_json::to_value(&bad).unwrap();
            run["generation"] = serde_json::json!("from a newer build");
            let key = format!("{}/{}", bad.run, bad.generation);
            insert_unreadable_factory(&store, owner, 2, "host_run", &key, run);
            let ended = foundry_proto::factory::HostRun {
                run: run_id("acme/tools", 2, 1),
                generation: 1,
                body: foundry_proto::factory::HostRunBody::Vims(Default::default()),
            };
            store
                .apply_factory(&fr(owner, 3, FactoryBody::HostRun(ended)), owner)
                .unwrap();
            let mut rx = store.changes();
            rx.borrow_and_update();
            let before = store.revision().unwrap();
            for _ in 0..2 {
                store.helds().unwrap();
                store.factory_versions().unwrap();
                store.host_sessions().unwrap();
                store.host_runs_beside("acme/widgets").unwrap();
            }
            assert_eq!(store.revision().unwrap(), before);
            assert!(!rx.has_changed().unwrap());
            let remembered: i64 = store
                .db
                .conn()
                .query_row(
                    "SELECT COUNT(*) FROM temp.factory_host_runs_ended",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(remembered, 1);
        });
    }

    #[test]
    fn write_own_allocates_version_and_stores_in_one_transaction() {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        let (v1, a1) = store.write_own(|v| workspace(owner, v)).unwrap();
        let (v2, a2) = store.write_own(|v| workspace(owner, v)).unwrap();
        assert_eq!((v1, a1), (1, Applied::Stored));
        assert_eq!((v2, a2), (2, Applied::Stored));
        assert_eq!(store.versions().unwrap().get(&owner), Some(&2));
    }

    #[test]
    fn settings_shared_reuses_arc_until_local_or_external_change() {
        let (dir, mut store) = open();
        let s1 = store.settings_shared().unwrap();
        let s2 = store.settings_shared().unwrap();
        assert!(std::sync::Arc::ptr_eq(&s1, &s2));

        let mut next = s1.as_ref().clone();
        next.seq += 1;
        store.apply_settings(next.clone()).unwrap();
        let s3 = store.settings_shared().unwrap();
        assert!(!std::sync::Arc::ptr_eq(&s1, &s3));
        assert_eq!(s3.seq, next.seq);

        let ext = rusqlite::Connection::open(dir.path().join("foundry.db")).unwrap();
        next.seq += 1;
        ext.execute(
            "UPDATE settings SET seq = ?1, settings = ?2 WHERE only = 1",
            params![next.seq as i64, serde_json::to_string(&next).unwrap()],
        )
        .unwrap();
        let s4 = store.settings_shared().unwrap();
        assert!(!std::sync::Arc::ptr_eq(&s3, &s4));
        assert_eq!(s4.seq, next.seq);
    }

    #[test]
    fn each_write_moves_the_generation_of_its_scope_and_no_other() {
        let (_dir, mut store) = open();
        let peer = MachineId::random();
        let generations = |store: &Store| {
            (
                store.db.fleet_revision().unwrap().0,
                store.db.settings_revision().unwrap().0,
            )
        };
        let (fleet, settings) = generations(&store);
        let mut next = store.settings().unwrap();
        next.seq += 1;
        assert!(store.apply_settings(next).unwrap());
        assert_eq!(generations(&store), (fleet, settings + 1));

        let (fleet, settings) = generations(&store);
        store.apply(&workspace(peer, 1), peer).unwrap();
        store.write_own(|v| workspace(peer, v + 10)).unwrap();
        store.note_factory_link(peer, 3).unwrap();
        store.factory_caught_up(peer, 3).unwrap();
        assert_eq!(generations(&store), (fleet + 4, settings));

        let (fleet, settings) = generations(&store);
        store.own_next_version().unwrap();
        store.own_next_factory_version().unwrap();
        store.record_usage(120, 0.5, 0.5).unwrap();
        store.forget_usage_before(180).unwrap();
        assert_eq!(generations(&store), (fleet, settings));
    }

    #[test]
    fn a_factory_write_moves_the_fleet_generation_unless_it_holds_only_run_events() {
        let (_dir, mut store) = open();
        let (me, peer) = (MachineId::random(), MachineId::random());
        let run = RunId::new("acme/scope", 1, 1).unwrap();
        let fleet = |store: &Store| store.db.fleet_revision().unwrap().0;
        let event = |owner, version| run_event(owner, version, &run, 1, version);

        let before = fleet(&store);
        store
            .apply_factory_batch(&[event(peer, 1), event(peer, 2)], peer, |_| {}, |_| {})
            .unwrap();
        assert_eq!(fleet(&store), before);

        store
            .apply_factory_batch(
                &[event(peer, 3), held(peer, 4, &["bot"]), event(peer, 5)],
                peer,
                |_| {},
                |_| {},
            )
            .unwrap();
        assert_eq!(fleet(&store), before + 1);
        assert_eq!(
            store.helds().unwrap().get(&peer),
            Some(&held_body(&["bot"]))
        );

        let before = fleet(&store);
        store.write_own_factory(me, event(me, 0).body).unwrap();
        assert_eq!(fleet(&store), before);
        store
            .write_own_factory(me, FactoryBody::Turn(turn_body(SessionId::random(), 1)))
            .unwrap();
        assert_eq!(fleet(&store), before + 1);
    }

    #[test]
    #[should_panic(expected = "a write declared Settings changed records")]
    fn a_write_that_changes_a_table_outside_its_scope_fails_the_test() {
        let (_dir, mut store) = open();
        let _ = store.db.write(super::db::Touched::Settings, |tx| {
            tx.execute(
                "INSERT INTO records (kind, id, owner, version, record) \
                 VALUES ('x', 'a', 'o', 1, '{}')",
                [],
            )?;
            Ok(())
        });
    }

    #[test]
    fn every_table_the_store_creates_has_a_write_scope() {
        let (_dir, store) = open();
        let tables: Vec<String> = store
            .db
            .conn()
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(!tables.is_empty());
        for table in tables {
            assert!(
                super::db::TABLES.iter().any(|(name, _)| *name == table),
                "{table} has no write scope"
            );
        }
    }
}

mod machine_sample_by_key {
    use super::*;

    #[test]
    fn it_gives_one_machines_sample_past_a_row_this_build_cannot_read() {
        let (_dir, mut store) = open();
        let (owner, other) = (MachineId::random(), MachineId::random());
        assert_eq!(store.machine_sample(owner).unwrap(), None);
        insert_unreadable(&store, owner, 1, "printer", "{}");
        store.apply(&sample(other, 1), other).unwrap();
        assert_eq!(store.machine_sample(owner).unwrap(), None);
        store.apply(&sample(owner, 2), owner).unwrap();
        store.apply(&sample(owner, 3), owner).unwrap();
        let held = store.machine_sample(owner).unwrap().unwrap();
        assert_eq!((held.owner, held.version, held.deleted), (owner, 3, false));
        store.apply(&deleted(sample(owner, 4)), owner).unwrap();
        assert!(store.machine_sample(owner).unwrap().unwrap().deleted);
    }

    #[test]
    fn a_machine_is_placed_past_a_row_this_build_cannot_read() {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        store.apply(&sample(owner, 1), owner).unwrap();
        insert_unreadable(&store, owner, 2, "printer", "{}");
        let online = [owner].into();
        assert_eq!(
            crate::placement::why_not(&store, &SharedSettings::default(), &online, owner).unwrap(),
            None
        );
    }
}

mod over_limit_index {
    use super::*;

    #[test]
    fn the_over_limit_read_seeks_its_own_index_and_scans_no_other_row() {
        let (_dir, store) = open();
        let steps = plan(&store, factory::OVER_LIMIT_SLOTS).join("\n");
        assert!(
            steps.contains("factory_records_schedule_event_name") && !steps.contains("SCAN"),
            "over_limit_trails_since plan: {steps}"
        );
    }
}

mod thread_revision {
    use foundry_proto::director_thread::{
        DirectorAnswer, DirectorEvent, DirectorEventKind, DirectorMessage, DirectorMessageId,
        DirectorReply, DirectorSummary,
    };
    use foundry_proto::settings::Stamp;

    use super::*;

    const AT: &str = "2026-12-22T09:00:00.000Z";

    fn message(place: Stamp) -> FactoryBody {
        FactoryBody::DirectorMessage(DirectorMessage {
            id: DirectorMessageId(uuid::Uuid::from_u128(7)),
            place,
            at: AT.into(),
            text: "Why?".into(),
        })
    }

    fn entries(place: Stamp) -> [FactoryBody; 4] {
        [
            message(place),
            FactoryBody::DirectorReply(DirectorReply {
                place,
                at: AT.into(),
                message: DirectorMessageId(uuid::Uuid::from_u128(7)),
                answer: DirectorAnswer::Answered { text: "So.".into() },
                work: None,
                actions: Vec::new(),
                left: 0,
                follow_up: false,
                decision: None,
            }),
            FactoryBody::DirectorEvent(DirectorEvent {
                place,
                at: AT.into(),
                project: None,
                issue: None,
                run: None,
                event: DirectorEventKind::DraftMade,
                text: "One.".into(),
                work: None,
            }),
            FactoryBody::DirectorSummary(DirectorSummary {
                place,
                at: AT.into(),
                covers: vec![],
                text: "One.".into(),
                learnings: vec![],
            }),
        ]
    }

    fn revisions(store: &Store) -> (u64, u64) {
        (
            store.thread_revision().unwrap().0,
            store.fleet_revision().unwrap().0,
        )
    }

    #[test]
    fn every_kind_of_entry_moves_it_whichever_machine_wrote_it() {
        let (_dir, mut store) = open();
        let (me, peer) = (MachineId::random(), MachineId::random());
        for seq in 1..=4 {
            let (thread, fleet) = revisions(&store);
            let mine = entries(Stamp { seq, by: me })[seq as usize - 1].clone();
            store.write_own_factory(me, mine).unwrap();
            assert_eq!(revisions(&store), (thread + 1, fleet + 1), "own {seq}");

            let theirs = entries(Stamp { seq, by: peer })[seq as usize - 1].clone();
            store.apply_factory(&fr(peer, seq, theirs), peer).unwrap();
            assert_eq!(revisions(&store), (thread + 2, fleet + 2), "peer {seq}");
        }
    }

    #[test]
    fn an_actions_record_moves_it() {
        use foundry_proto::director_thread::{DirectorAct, DirectorAction, DirectorActionState};
        let (_dir, mut store) = open();
        let me = MachineId::random();
        let (thread, fleet) = revisions(&store);
        store
            .write_own_factory(
                me,
                FactoryBody::DirectorAction(DirectorAction {
                    message: DirectorMessageId(uuid::Uuid::from_u128(7)),
                    reply: Stamp { seq: 1, by: me },
                    index: 0,
                    at: AT.into(),
                    act: DirectorAct::Unknown,
                    before: None,
                    releases: Vec::new(),
                    result: None,
                    state: DirectorActionState::Asked,
                    council: None,
                }),
            )
            .unwrap();
        assert_eq!(revisions(&store), (thread + 1, fleet + 1));
    }

    #[test]
    fn an_entry_moves_it_when_it_comes_with_other_records() {
        let (_dir, mut store) = open();
        let (me, peer) = (MachineId::random(), MachineId::random());
        let run = RunId::new("acme/scope", 1, 1).unwrap();
        let (thread, fleet) = revisions(&store);
        let batch = [
            run_event(peer, 1, &run, 1, 1),
            held(peer, 2, &["bot"]),
            fr(peer, 3, message(Stamp { seq: 1, by: peer })),
            run_event(peer, 4, &run, 1, 4),
        ];
        store
            .apply_factory_batch(&batch, peer, |_| {}, |_| {})
            .unwrap();
        assert_eq!(revisions(&store), (thread + 1, fleet + 1));

        store.write_thread_entry(me, message).unwrap();
        assert_eq!(revisions(&store), (thread + 2, fleet + 2));

        let event = run_event(me, 0, &run, 1, 1).body;
        store.write_own_factory_telling(me, event, message).unwrap();
        assert_eq!(revisions(&store), (thread + 3, fleet + 3));
    }

    #[test]
    fn nothing_outside_the_thread_moves_it() {
        let (_dir, mut store) = open();
        let (me, peer) = (MachineId::random(), MachineId::random());
        let run = RunId::new("acme/scope", 1, 1).unwrap();
        let (before, _) = revisions(&store);

        store.apply(&sample(peer, 1), peer).unwrap();
        store.write_own(|version| sample(me, version)).unwrap();
        store.apply(&workspace(peer, 2), peer).unwrap();
        let batch = [run_event(peer, 1, &run, 1, 1), held(peer, 2, &["bot"])];
        store
            .apply_factory_batch(&batch, peer, |_| {}, |_| {})
            .unwrap();
        let turn = FactoryBody::Turn(turn_body(SessionId::random(), 1));
        store.write_own_factory(me, turn).unwrap();
        store.own_next_factory_version().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        assert!(store.apply_settings(settings).unwrap());

        assert_eq!(revisions(&store).0, before);
    }
}

mod raise_own_versions {
    use super::*;

    fn next_versions(store: &mut Store) -> (u64, u64) {
        (
            store.own_next_version().unwrap(),
            store.own_next_factory_version().unwrap(),
        )
    }

    #[test]
    fn the_next_versions_follow_the_numbers_raised_to_across_a_reopen() {
        let (dir, mut store) = open();
        assert!(store.raise_own_versions(500, 700).unwrap());
        drop(store);
        let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
        assert_eq!(next_versions(&mut store), (501, 701));
        drop(store);
        let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
        assert_eq!(next_versions(&mut store), (502, 702));
    }

    #[test]
    fn a_raise_moves_the_very_next_versions_of_the_open_store() {
        let (_dir, mut store) = open();
        assert_eq!(next_versions(&mut store), (1, 1));
        assert!(store.raise_own_versions(500, 700).unwrap());
        assert_eq!(next_versions(&mut store), (501, 701));
    }

    #[test]
    fn a_number_at_or_below_a_counter_leaves_it() {
        let (_dir, mut store) = open();
        assert!(store.raise_own_versions(500, 700).unwrap());
        for (records, factory) in [(500, 700), (499, 699), (0, 0)] {
            assert!(!store.raise_own_versions(records, factory).unwrap());
        }
        assert_eq!(next_versions(&mut store), (501, 701));
    }

    #[test]
    fn one_counter_rises_when_only_its_number_is_higher() {
        let (_dir, mut store) = open();
        assert!(store.raise_own_versions(500, 700).unwrap());
        assert!(store.raise_own_versions(600, 10).unwrap());
        assert_eq!(next_versions(&mut store), (601, 701));
        assert!(store.raise_own_versions(10, 800).unwrap());
        assert_eq!(next_versions(&mut store), (602, 801));
    }

    #[test]
    fn a_raise_that_moves_neither_counter_writes_nothing() {
        let (_dir, mut store) = open();
        let unwritten = store.revision().unwrap();
        assert!(!store.raise_own_versions(0, 0).unwrap());
        assert_eq!(store.revision().unwrap(), unwritten);

        assert!(store.raise_own_versions(500, 700).unwrap());
        let raised = store.revision().unwrap();
        assert_ne!(raised, unwritten);
        assert!(!store.raise_own_versions(500, 700).unwrap());
        assert!(!store.raise_own_versions(3, 4).unwrap());
        assert_eq!(store.revision().unwrap(), raised);
    }
    #[test]
    fn the_records_a_raise_leaves_below_are_this_machines_own_and_only_where_a_counter_rises() {
        let (_dir, mut store) = open();
        let (me, other) = (MachineId::random(), MachineId::random());
        for owner in [me, other] {
            for version in 1..=2 {
                let mut record = workspace(owner, version);
                if let AnyRecord::Workspace(record) = &mut record {
                    record.body.id = WorkspaceId::random();
                }
                assert_eq!(store.apply(&record, owner).unwrap(), Applied::Stored);
            }
        }
        let event = FactoryBody::RunEvent(RunEvent {
            run: RunId::new("original-solutions/foundry", 2667, 1).unwrap(),
            generation: 1,
            ts: "2026-12-31T10:40:00.000Z".into(),
            ms: 1_798_713_600_000,
            event: "gate_failed".into(),
            data: serde_json::json!({}),
            cause: None,
        });
        store.write_own_factory(me, event).unwrap();
        store.raise_own_versions(2, 3).unwrap();

        assert_eq!(store.own_left_below(me, 3, 4).unwrap(), (2, 1));
        assert_eq!(store.own_left_below(me, 3, 3).unwrap(), (2, 0));
        assert_eq!(store.own_left_below(me, 2, 4).unwrap(), (0, 1));
        assert_eq!(store.own_left_below(me, 2, 3).unwrap(), (0, 0));
        assert_eq!(
            store.own_left_below(MachineId::random(), 500, 700).unwrap(),
            (0, 0)
        );
    }
}

mod sessions_of_a_gate {
    use foundry_proto::record::{GatePart, GateSession};

    use super::*;

    fn gate() -> GateSession {
        GateSession {
            run: "original-solutions__foundry__3001__1".parse().unwrap(),
            k: 1,
            part: GatePart::Criteria,
            head: "a".repeat(40),
        }
    }

    #[test]
    fn a_resumed_one_takes_no_session_slot_and_the_gates_own_does() {
        for (from, counted) in [(None, 1), (Some(SessionId::random()), 0)] {
            let (_dir, mut store) = open();
            let me = MachineId::random();
            let live = AnyRecord::Session(Record {
                owner: me,
                version: 1,
                deleted: false,
                body: Session {
                    state: SessionState::Working,
                    gate: Some(gate()),
                    resumed_from: from,
                    ..Session::fixture()
                },
            });
            store.apply(&live, me).unwrap();
            assert_eq!(store.live_session_count(me).unwrap(), counted, "{from:?}");
        }
    }
}

mod review_seats_and_the_session_limit {
    use foundry_proto::record::{ReviewOutcome, ReviewSession};

    use super::*;

    fn put(
        store: &mut Store,
        me: MachineId,
        review: Option<(&str, Option<ReviewOutcome>)>,
        resumed_from: Option<SessionId>,
    ) {
        let record = AnyRecord::Session(Record {
            owner: me,
            version: store.own_next_version().unwrap(),
            deleted: false,
            body: Session {
                id: SessionId::random(),
                state: SessionState::Working,
                resumed_from,
                review: review.map(|(persona, outcome)| ReviewSession {
                    pull_request: Some(12),
                    round: 3,
                    persona: persona.into(),
                    head: "a".repeat(40),
                    outcome,
                }),
                ..Session::fixture()
            },
        });
        store.apply(&record, me).unwrap();
    }

    #[test]
    fn the_personas_and_the_checker_of_a_review_are_not_counted() {
        let (_dir, mut store) = open();
        let me = MachineId::random();
        put(&mut store, me, None, None);

        for persona in ["security", "blind", "checker"] {
            put(&mut store, me, Some((persona, None)), None);
            put(
                &mut store,
                me,
                Some((persona, Some(ReviewOutcome::Finished))),
                None,
            );
        }

        assert_eq!(store.live_session_count(me).unwrap(), 1);
    }

    #[test]
    fn a_review_session_a_person_resumed_is_counted() {
        let (_dir, mut store) = open();
        let me = MachineId::random();

        put(
            &mut store,
            me,
            Some(("security", Some(ReviewOutcome::Finished))),
            Some(SessionId::random()),
        );

        assert_eq!(store.live_session_count(me).unwrap(), 1);
    }
}
