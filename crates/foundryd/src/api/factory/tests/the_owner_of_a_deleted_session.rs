use super::*;
use foundry_proto::record::{AnyRecord, Record, Session};
use foundry_proto::state::SessionState;

#[tokio::test]
async fn is_asked_to_resume_it_and_whether_it_did_and_is_sent_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let api = super::review_session::api(dir.path());
    let (owner, id) = (MachineId::random(), SessionId::random());
    let deleted = AnyRecord::Session(Record {
        owner,
        version: 1,
        deleted: true,
        body: Session {
            id,
            workspace: WorkspaceId::random(),
            terminal: TerminalId::random(),
            model: "opus".into(),
            state: SessionState::Working,
            ..Session::fixture()
        },
    });
    api.store.lock().unwrap().apply(&deleted, owner).unwrap();
    for (worker, answered) in [
        (Worker::Resume(id), Owner::There(owner)),
        (Worker::Resumed(id), Owner::There(owner)),
        (Worker::Message(id), Owner::Unknown),
        (Worker::Turn(id), Owner::Unknown),
    ] {
        assert_eq!(
            carry::worker_owner(&api, worker, &Bytes::new())
                .await
                .unwrap(),
            answered,
            "{worker:?}"
        );
    }
}
