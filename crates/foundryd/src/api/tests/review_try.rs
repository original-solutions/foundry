use serde_json::json;

use super::*;
use crate::review_gate::finding::Earlier;
use foundry_proto::ids::ProjectId;

fn reviewed() -> Reviewed {
    Reviewed {
        personas: Vec::new(),
        checked: false,
        did: Vec::new(),
        open: Vec::new(),
        fixed: Vec::new(),
        binary: Vec::new(),
        earlier: Vec::new(),
        whole: None,
        ran: String::new(),
        score: 5,
    }
}

async fn settled(jobs: &Jobs, id: WorkspaceId) -> TryState {
    for _ in 0..1000 {
        match jobs.state(id) {
            Some(TryState::Running) => tokio::task::yield_now().await,
            Some(state) => return state,
            None => panic!("the review is not known"),
        }
    }
    panic!("the review never finished");
}

fn asked() -> TryAsked {
    TryAsked {
        project: ProjectId(uuid::Uuid::new_v4()),
        base: "a".repeat(40),
        head: "b".repeat(40),
        since: None,
        pull_request: None,
        checkout: PathBuf::from("/repo"),
        text: String::new(),
        issue: String::new(),
        comments: Vec::new(),
        earlier: Vec::new(),
        personas: Vec::new(),
    }
}

fn rejected(asked: &TryAsked) -> String {
    match prompts(asked) {
        Err(ApiError::Rejected(StatusCode::BAD_REQUEST, why)) => why,
        Err(_) => panic!("rejected in another way"),
        Ok(_) => panic!("the request was taken"),
    }
}

fn id() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::new_v4())
}

fn why(state: TryState) -> String {
    match state {
        TryState::Incomplete { why } => why,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_review_is_running_until_it_gives_its_result() {
    let jobs = Jobs::default();
    let (tell, told) = tokio::sync::oneshot::channel::<()>();
    let one = id();
    jobs.begin(one, |_| async move {
        told.await.unwrap();
        Ok(reviewed())
    });
    assert!(matches!(jobs.state(one), Some(TryState::Running)));
    assert!(jobs.state(id()).is_none());
    tell.send(()).unwrap();
    match settled(&jobs, one).await {
        TryState::Done { result } => assert_eq!(*result, reviewed()),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_review_that_cannot_finish_says_why_without_a_secret() {
    let jobs = Jobs::default();
    let one = id();
    jobs.begin(one, |_| async {
        Err("cannot read https://bot:hunter2@example.com/r".to_owned())
    });
    let why = why(settled(&jobs, one).await);
    assert!(why.contains("cannot read"), "{why}");
    assert!(!why.contains("hunter2"), "{why}");
}

#[tokio::test]
async fn a_review_that_panics_is_incomplete_and_not_running_for_ever() {
    let jobs = Jobs::default();
    let one = id();
    jobs.begin(one, |_| async { panic!("no") });
    assert_eq!(why(settled(&jobs, one).await), BROKE_OFF);
}

#[tokio::test]
async fn a_stopped_review_is_incomplete_whatever_its_work_gave() {
    let jobs = Jobs::default();
    let (one, other) = (id(), id());
    let (tell, told) = tokio::sync::oneshot::channel::<()>();
    jobs.begin(one, |_| async move {
        told.await.unwrap();
        Ok(reviewed())
    });
    jobs.begin(other, |_| async { Ok(reviewed()) });
    jobs.stop(one);
    tell.send(()).unwrap();
    assert_eq!(why(settled(&jobs, one).await), STOPPED);
    assert!(matches!(settled(&jobs, other).await, TryState::Done { .. }));
}

#[test]
fn a_persona_that_does_not_exist_is_refused_before_anything_starts() {
    let why = rejected(&TryAsked {
        personas: vec!["nobody".to_owned()],
        ..asked()
    });
    assert!(why.contains("nobody"), "{why}");
    assert!(why.contains("bug-analyst"), "{why}");
}

#[test]
fn only_the_personas_asked_for_are_on() {
    let prompts = prompts(&TryAsked {
        personas: vec!["security".to_owned()],
        ..asked()
    })
    .unwrap_or_else(|_| panic!("refused"));
    let on: Vec<&str> = prompts
        .personas
        .iter()
        .filter(|one| one.on)
        .map(|one| one.id.as_str())
        .collect();
    assert_eq!(on, ["security"]);
}

#[test]
fn a_checkout_named_from_the_callers_folder_is_refused() {
    let why = rejected(&TryAsked {
        checkout: PathBuf::from("repo"),
        ..asked()
    });
    assert!(why.contains("absolute"), "{why}");
}

#[test]
fn an_earlier_finding_given_twice_is_refused() {
    let one: Earlier = serde_json::from_value(json!({
        "id": "f1", "state": "open", "title": "t", "scenario": "s",
        "severity": "action", "sites": ["a.rs:1"],
    }))
    .unwrap();
    let why = rejected(&TryAsked {
        earlier: vec![one.clone(), one],
        ..asked()
    });
    assert!(why.contains("f1"), "{why}");
}

#[test]
fn the_state_of_a_review_reads_back_as_it_was_written() {
    let running = serde_json::to_value(TryState::Running).unwrap();
    assert_eq!(running, json!({"state": "running"}));
    let done = serde_json::to_value(TryState::Done {
        result: Box::new(reviewed()),
    })
    .unwrap();
    assert_eq!(done["state"], "done");
    assert_eq!(done["result"]["score"], 5);
    assert!(matches!(
        serde_json::from_value(done).unwrap(),
        TryState::Done { .. }
    ));
}

#[tokio::test(start_paused = true)]
async fn the_work_goes_on_after_its_request_is_dropped_and_is_told_so() {
    let told = Arc::new(Mutex::new(Vec::new()));
    let tell = told.clone();
    let request = for_caller(move |caller| async move {
        lock(&tell).push(caller.gone());
        tokio::time::sleep(Duration::from_secs(5)).await;
        lock(&tell).push(caller.gone());
        Ok(())
    });
    let waited = tokio::time::timeout(Duration::from_secs(1), request).await;
    assert!(waited.is_err(), "the request was answered early");
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(*lock(&told), [false, true]);
}

#[tokio::test]
async fn a_request_waited_for_gets_what_the_work_gives() {
    assert!(matches!(
        for_caller(|caller| async move { Ok(caller.gone()) }).await,
        Ok(false)
    ));
    let refused =
        for_caller(|_| async { Err::<(), _>(ApiError::NotFound("gone".to_owned())) }).await;
    assert!(matches!(refused, Err(ApiError::NotFound(why)) if why == "gone"));
    let broke: Result<(), ApiError> = for_caller(|_| async { panic!("a fault") }).await;
    assert!(matches!(
        broke,
        Err(ApiError::Rejected(StatusCode::INTERNAL_SERVER_ERROR, why)) if why == BROKE_OFF
    ));
}
