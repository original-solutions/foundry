use foundry_proto::factory::{IdentityKey, Provider};
use foundry_proto::ids::{ProjectId, TerminalId};
use foundry_proto::record::{SessionAccount, Terminal, Workspace};
use foundry_proto::state::TerminalState;

use super::unsettle::{ended, put};
use super::*;

fn write(f: &Fixture, record: impl FnOnce(MachineId, u64) -> AnyRecord) {
    let mut store = f.store.lock().unwrap();
    store.write_own(|version| record(f.me, version)).unwrap();
}

fn terminal(f: &Fixture, id: TerminalId, workspace: WorkspaceId, deleted: bool) {
    write(f, |owner, version| {
        AnyRecord::Terminal(Record {
            owner,
            version,
            deleted,
            body: Terminal {
                id,
                workspace,
                state: TerminalState::Exited,
                exit_code: Some(0),
            },
        })
    });
}

fn workspace(f: &Fixture, id: WorkspaceId, deleted: bool) {
    write(f, |owner, version| {
        AnyRecord::Workspace(Record {
            owner,
            version,
            deleted,
            body: Workspace {
                id,
                project: ProjectId::random(),
                name: "w".into(),
                branch: "feature".into(),
                base: "main".into(),
                setup: None,
            },
        })
    });
}

pub(super) fn spoil_the_workspace(f: &Fixture, id: WorkspaceId) {
    spoil(f, "workspace", &id.to_string());
}

pub(super) fn spoil(f: &Fixture, kind: &str, id: &str) {
    let db = rusqlite::Connection::open(f.data.path().join("foundry.db")).unwrap();
    let spoilt = db
        .execute(
            "UPDATE records SET record = '{}' WHERE kind = ?1 AND id = ?2",
            [kind, id],
        )
        .unwrap();
    assert_eq!(spoilt, 1);
}

fn unsettled(f: &Fixture) -> Session {
    Session {
        conversation: None,
        transcript: None,
        ..ended(f)
    }
}

async fn deleted_after_a_pass<const N: usize>(f: &Fixture, ids: [SessionId; N]) -> [bool; N] {
    f.sessions.expire_settled().await;
    let store = f.store.lock().unwrap();
    ids.map(|id| store.session(id).unwrap().unwrap().deleted)
}

#[tokio::test]
async fn sessions_without_a_conversation_go_once_their_terminal_and_workspace_are_deleted() {
    let f = Fixture::new("[]").await;
    let (home, shell) = (WorkspaceId::random(), TerminalId::random());
    workspace(&f, home, false);
    terminal(&f, shell, home, false);
    let here = |body: Session| {
        put(
            &f,
            f.me,
            false,
            Session {
                workspace: home,
                terminal: shell,
                ..body
            },
        )
    };
    let dated = here(unsettled(&f));
    let undated = here(Session {
        since: None,
        ..unsettled(&f)
    });
    let settled = here(ended(&f));
    let ids = [dated, undated, settled];

    assert_eq!(deleted_after_a_pass(&f, ids).await, [false; 3]);

    terminal(&f, shell, home, true);
    assert_eq!(deleted_after_a_pass(&f, ids).await, [false; 3]);

    workspace(&f, home, true);
    assert_eq!(deleted_after_a_pass(&f, ids).await, [true, true, false]);
    let kept = f.record(settled).unwrap().body;
    assert_eq!(kept.conversation.as_deref(), Some("conv-a"));
}

#[tokio::test]
async fn an_unreadable_workspace_keeps_its_session_and_does_not_block_the_next() {
    let f = Fixture::new("[]").await;
    let [unreadable, archived] = [(); 2].map(|()| {
        let home = WorkspaceId::random();
        workspace(&f, home, true);
        put(
            &f,
            f.me,
            false,
            Session {
                workspace: home,
                ..unsettled(&f)
            },
        )
    });
    spoil_the_workspace(&f, f.record(unreadable).unwrap().body.workspace);

    let deleted = deleted_after_a_pass(&f, [unreadable, archived]).await;

    assert_eq!(deleted, [false, true]);
}

#[tokio::test]
async fn its_profile_and_folder_go_with_it_and_another_machines_session_is_untouched() {
    let f = Fixture::new("[]").await;
    let codex = Session {
        provider: Provider::Codex,
        account: Some(SessionAccount {
            identity: IdentityKey::new("org", "a@example.com"),
            directory: f.home.path().to_string_lossy().into_owned(),
            past_gateway: false,
        }),
        ..unsettled(&f)
    };
    let agy = Session {
        provider: Provider::Antigravity,
        ..unsettled(&f)
    };
    let theirs = Session {
        id: SessionId::random(),
        ..codex.clone()
    };
    let [profile, their_profile] =
        [&codex, &theirs].map(|body| super::codex::profile_path(f.home.path(), body.id));
    for path in [&profile, &their_profile] {
        std::fs::write(path, "").unwrap();
    }
    let folder = super::super::antigravity::folder(f.data.path(), agy.id);
    std::fs::create_dir_all(&folder).unwrap();
    let codex = put(&f, f.me, false, codex);
    let agy = put(&f, f.me, false, agy);
    let theirs = put(&f, MachineId::random(), false, theirs);

    let deleted = deleted_after_a_pass(&f, [codex, agy, theirs]).await;

    assert_eq!(deleted, [true, true, false]);
    assert!(!profile.exists());
    assert!(!folder.exists());
    assert!(their_profile.exists());
}
