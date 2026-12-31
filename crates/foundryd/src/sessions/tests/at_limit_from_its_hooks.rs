use foundry_proto::factory::{AccountRecord, AccountStatus, AtLimit, FactoryBody, FactoryRecord};
use foundry_proto::ids::AccountId;

use crate::store::Applied;

use super::start_on_an_account::{account, chosen, held_login};
use super::*;

const SCRIPT: &str = "
- hook: {event: SessionStart}
- wait_input
- hook: {event: StopFailure, error: rate_limit}
- wait_input
- hook: {event: Stop, background_tasks: []}
- wait_input
";

pub(super) async fn served(f: &mut Fixture) {
    f.server.abort();
    let _ = (&mut f.server).await;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", f.port))
        .await
        .unwrap();
    let router = f.sessions.router();
    f.server = tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
}

pub(super) fn held(f: &Fixture, record: &AccountRecord) -> AccountRecord {
    f.store
        .lock()
        .unwrap()
        .accounts()
        .unwrap()
        .into_iter()
        .find(|held| held.id == record.id)
        .unwrap()
}

#[tokio::test]
async fn a_rate_limit_marks_the_sessions_account_at_limit_and_its_next_completed_turn_clears_it() {
    let mut f = Fixture::new(SCRIPT).await;
    held_login(&mut f, None);
    served(&mut f).await;
    let record = account(&f, "a@example.com", AccountStatus::Ready);
    let id = chosen(&f, StartChoice::default()).await.unwrap();

    f.enter(id).await;
    until("the account to be at limit", || {
        held(&f, &record).status == AccountStatus::AtLimit
    })
    .await;
    assert_eq!(
        held(&f, &record).at_limit,
        Some(AtLimit {
            session: id,
            name: id.to_string()[..8].to_owned()
        })
    );

    f.enter(id).await;
    until("the account to be ready", || {
        held(&f, &record).status == AccountStatus::Ready
    })
    .await;
    assert_eq!(held(&f, &record).at_limit, None);
}

const WAITS: &str = "- hook: {event: SessionStart}\n- wait_input\n";

const LIMITED_WITH_AN_AGENT_AT_WORK: &str = r#"{"hook_event_name":"StopFailure","error":"rate_limit","last_assistant_message":"API Error: Request rejected (429)","background_tasks":[{"id":"a1","type":"subagent","status":"running"}]}"#;

const FAILED_WITH_AN_AGENT_AT_WORK: &str = r#"{"hook_event_name":"StopFailure","error":"server_error","background_tasks":[{"id":"a1","type":"subagent","status":"running"}]}"#;

const STOPPED_WITH_AN_AGENT_AT_WORK: &str = r#"{"hook_event_name":"Stop","last_assistant_message":"waiting on the agent","background_tasks":[{"id":"a1","type":"subagent","status":"running"}]}"#;

const LIMITED: &str = r#"{"hook_event_name":"StopFailure","error":"rate_limit"}"#;

async fn started_on_an_account(f: &mut Fixture) -> (AccountRecord, SessionId) {
    held_login(f, None);
    served(f).await;
    let record = account(f, "a@example.com", AccountStatus::Ready);
    let id = chosen(f, StartChoice::default()).await.unwrap();
    f.until_state(id, SessionState::Idle).await;
    (record, id)
}

#[tokio::test]
async fn a_rate_limit_that_leaves_an_agent_at_work_still_marks_at_limit_and_only_a_stop_clears_it()
{
    let mut f = Fixture::new(WAITS).await;
    let (record, id) = started_on_an_account(&mut f).await;

    assert_eq!(
        post(f.url(id), Some(f.token(id)), LIMITED_WITH_AN_AGENT_AT_WORK).await,
        204
    );
    assert_eq!(held(&f, &record).status, AccountStatus::AtLimit);
    assert_eq!(held(&f, &record).at_limit.map(|by| by.session), Some(id));

    assert_eq!(
        post(f.url(id), Some(f.token(id)), FAILED_WITH_AN_AGENT_AT_WORK).await,
        204
    );
    assert_eq!(held(&f, &record).status, AccountStatus::AtLimit);

    assert_eq!(
        post(f.url(id), Some(f.token(id)), STOPPED_WITH_AN_AGENT_AT_WORK).await,
        204
    );
    assert_eq!(held(&f, &record).status, AccountStatus::Ready);
    assert_eq!(held(&f, &record).at_limit, None);
}

mod failed_from_its_hooks {
    use foundry_proto::factory::AccountKind;

    use super::super::start_on_an_account::key;
    use super::*;

    const REFUSED: [&str; 2] = [
        r#"{"hook_event_name":"StopFailure","error":"authentication_failed"}"#,
        r#"{"hook_event_name":"StopFailure","error":"billing_error"}"#,
    ];
    const BROKEN: &str = r#"{"hook_event_name":"StopFailure","error":"server_error"}"#;
    const UNKNOWN: &str = r#"{"hook_event_name":"StopFailure","error":"unknown"}"#;
    const STOPPED: &str = r#"{"hook_event_name":"Stop","last_assistant_message":"done"}"#;

    #[tokio::test]
    async fn a_key_the_vendor_refuses_is_failed_until_try_again_completes_a_turn() {
        let mut f = Fixture::new(WAITS).await;
        held_login(&mut f, None);
        served(&mut f).await;
        let key = key(&f, AccountKind::ApiKey, AccountStatus::Ready);
        let mut id = chosen(&f, StartChoice::default()).await.unwrap();

        for refused in REFUSED {
            assert_eq!(post(f.url(id), Some(f.token(id)), refused).await, 204);
            assert_eq!(held(&f, &key).status, AccountStatus::Failed, "{refused}");

            let error = chosen(&f, StartChoice::default()).await.unwrap_err();
            let SessionError::Account { reason, .. } = error else {
                panic!("{error:?}");
            };
            assert_eq!(reason, "account_turn_failed");

            id = chosen(
                &f,
                StartChoice {
                    try_again: true,
                    ..StartChoice::default()
                },
            )
            .await
            .unwrap();
            assert_eq!(post(f.url(id), Some(f.token(id)), BROKEN).await, 204);
            assert_eq!(held(&f, &key).status, AccountStatus::Failed);

            assert_eq!(post(f.url(id), Some(f.token(id)), STOPPED).await, 204);
            assert_eq!(held(&f, &key), key);
        }
    }

    #[tokio::test]
    async fn a_ready_key_whose_turn_breaks_for_another_reason_is_left_as_it_was() {
        let mut f = Fixture::new(WAITS).await;
        held_login(&mut f, None);
        served(&mut f).await;
        let key = key(&f, AccountKind::ApiKey, AccountStatus::Ready);
        let id = chosen(&f, StartChoice::default()).await.unwrap();

        for broken in [BROKEN, UNKNOWN] {
            assert_eq!(post(f.url(id), Some(f.token(id)), broken).await, 204);
            assert_eq!(held(&f, &key), key, "{broken}");
        }
    }

    #[tokio::test]
    async fn a_key_at_limit_from_its_first_limited_turn_starts_again_only_with_try_again() {
        let mut f = Fixture::new(WAITS).await;
        held_login(&mut f, None);
        served(&mut f).await;
        let key = key(&f, AccountKind::ApiKey, AccountStatus::Ready);
        let first = chosen(&f, StartChoice::default()).await.unwrap();

        assert_eq!(post(f.url(first), Some(f.token(first)), LIMITED).await, 204);
        assert_eq!(held(&f, &key).status, AccountStatus::AtLimit);
        assert_eq!(held(&f, &key).at_limit.map(|by| by.session), Some(first));

        let error = chosen(&f, StartChoice::default()).await.unwrap_err();
        let SessionError::Account { reason, said } = error else {
            panic!("{error:?}");
        };
        assert_eq!(reason, "account_at_limit");
        assert_eq!(
            said,
            "Team key hit its usage limit on this machine. Try again, or pick another account."
        );

        let again = StartChoice {
            try_again: true,
            ..StartChoice::default()
        };
        let next = chosen(&f, again).await.unwrap();
        assert_eq!(held(&f, &key).status, AccountStatus::AtLimit);

        assert_eq!(post(f.url(next), Some(f.token(next)), STOPPED).await, 204);
        assert_eq!(held(&f, &key), key);
    }

    #[tokio::test]
    async fn a_sign_in_the_vendor_refuses_is_left_as_it_was() {
        let mut f = Fixture::new(WAITS).await;
        let (record, id) = started_on_an_account(&mut f).await;
        let before = held(&f, &record);

        for refused in REFUSED {
            assert_eq!(post(f.url(id), Some(f.token(id)), refused).await, 204);
            assert_eq!(held(&f, &record), before, "{refused}");
        }
    }
}

#[tokio::test]
async fn a_rate_limit_leaves_a_peers_record_and_a_removed_record_of_the_same_identity_alone() {
    let mut f = Fixture::new(WAITS).await;
    let (record, id) = started_on_an_account(&mut f).await;
    let peer = MachineId::random();
    let peers = AccountRecord {
        id: AccountId::random(),
        owner: peer,
        ..record.clone()
    };
    let removed = AccountRecord {
        id: AccountId::random(),
        removed: true,
        ..record.clone()
    };
    {
        let mut store = f.store.lock().unwrap();
        let applied = store
            .apply_factory(
                &FactoryRecord {
                    owner: peer,
                    version: 1,
                    body: FactoryBody::Account(peers.clone()),
                },
                peer,
            )
            .unwrap();
        assert_eq!(applied, Applied::Stored);
        store
            .write_own_factory(f.me, FactoryBody::Account(removed.clone()))
            .unwrap();
    }

    assert_eq!(post(f.url(id), Some(f.token(id)), LIMITED).await, 204);

    assert_eq!(held(&f, &record).status, AccountStatus::AtLimit);
    assert_eq!(held(&f, &peers), peers);
    assert_eq!(held(&f, &removed), removed);
}

#[tokio::test]
async fn an_at_limit_mark_the_store_refuses_at_first_is_written_and_answered_204() {
    let mut f = Fixture::new(WAITS).await;
    let (record, id) = started_on_an_account(&mut f).await;
    f.store.lock().unwrap().fail(Op::ApplyFactory, 2);

    assert_eq!(post(f.url(id), Some(f.token(id)), LIMITED).await, 204);

    assert_eq!(held(&f, &record).status, AccountStatus::AtLimit);
}

#[tokio::test]
async fn an_at_limit_mark_the_store_never_takes_is_500_before_the_hook_command_gives_up() {
    let mut f = Fixture::new(WAITS).await;
    let (record, id) = started_on_an_account(&mut f).await;
    let before = held(&f, &record);
    f.store.lock().unwrap().fail(Op::ApplyFactory, usize::MAX);

    let asked = Instant::now();
    let answer = tokio::time::timeout(WAIT, post(f.url(id), Some(f.token(id)), LIMITED)).await;

    assert_eq!(answer.expect("an answer"), 500);
    assert!(
        asked.elapsed() < Duration::from_secs(5),
        "{:?}",
        asked.elapsed()
    );
    f.store.lock().unwrap().fail(Op::ApplyFactory, 0);
    assert_eq!(held(&f, &record), before);
}
