use foundry_proto::factory::{AccountStatus, IdentityKey, RunId};
use foundry_proto::ids::ProjectId;
use foundry_proto::record::{ReviewOutcome, ReviewSession, SessionAccount, Workspace};

use super::start_on_an_account::{ORG, account, held_login};
use super::unsettle::{ended, put};
use super::*;
use crate::sessions::reviews::{DELETED_A_PASS, FAILED_A_PASS, STILL_RUNNING};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const PULL_REQUEST: u64 = 7;
const EMAIL: &str = "a@example.com";
const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

fn ms(at: SystemTime) -> u64 {
    u64::try_from(at.duration_since(UNIX_EPOCH).unwrap().as_millis()).unwrap()
}

fn on(config: &Path) -> SessionAccount {
    SessionAccount {
        identity: IdentityKey::new(ORG, EMAIL),
        directory: config.to_string_lossy().into_owned(),
        past_gateway: false,
    }
}

fn workspace(f: &Fixture, project: ProjectId, owner: MachineId) -> WorkspaceId {
    let id = WorkspaceId::random();
    let mut store = f.store.lock().unwrap();
    let version = if owner == f.me {
        store.own_next_version().unwrap()
    } else {
        store.versions().unwrap().get(&owner).copied().unwrap_or(0) + 1
    };
    let record = Record {
        owner,
        version,
        deleted: true,
        body: Workspace {
            id,
            project,
            name: "w".into(),
            branch: "feature".into(),
            base: "main".into(),
            setup: None,
        },
    };
    store.apply(&AnyRecord::Workspace(record), owner).unwrap();
    id
}

struct Made {
    id: SessionId,
    transcript: PathBuf,
}

struct Pulls<'a> {
    f: &'a Fixture,
    project: ProjectId,
    pull_request: Option<u64>,
    config: PathBuf,
}

impl<'a> Pulls<'a> {
    fn new(f: &'a Fixture) -> Self {
        Self {
            f,
            project: ProjectId::random(),
            pull_request: Some(PULL_REQUEST),
            config: f.home.path().join("config"),
        }
    }

    fn session(&self, workspace: WorkspaceId, review: Option<ReviewSession>) -> Session {
        let conversation = format!("conv-{}", SessionId::random());
        let folder = self.config.join("projects").join("-repo");
        std::fs::create_dir_all(&folder).unwrap();
        let transcript = folder.join(format!("{conversation}.jsonl"));
        std::fs::write(
            &transcript,
            format!("{{\"type\":\"user\",\"sessionId\":\"{conversation}\"}}\n"),
        )
        .unwrap();
        Session {
            workspace,
            account: Some(on(&self.config)),
            conversation: Some(conversation),
            transcript: Some(transcript.to_string_lossy().into_owned()),
            review,
            ..ended(self.f)
        }
    }

    fn put(&self, body: Session) -> Made {
        let transcript = PathBuf::from(body.transcript.clone().unwrap());
        Made {
            id: put(self.f, self.f.me, false, body),
            transcript,
        }
    }

    fn of(&self, round: u32, persona: &str, outcome: Option<ReviewOutcome>) -> ReviewSession {
        ReviewSession {
            pull_request: self.pull_request,
            round,
            persona: persona.into(),
            head: HEAD.into(),
            outcome,
            ..ReviewSession::default()
        }
    }

    fn review(&self, round: u32, outcome: Option<ReviewOutcome>) -> [Made; 2] {
        let at = workspace(self.f, self.project, self.f.me);
        ["security", "checker"]
            .map(|who| self.put(self.session(at, Some(self.of(round, who, outcome)))))
    }
}

fn kept(f: &Fixture, made: &Made) -> bool {
    let record = f.store.lock().unwrap().session(made.id).unwrap().unwrap();
    assert_eq!(!record.deleted, made.transcript.exists(), "{}", made.id);
    !record.deleted
}

const FINISHED: Option<ReviewOutcome> = Some(ReviewOutcome::Finished);
const INCOMPLETE: Option<ReviewOutcome> = Some(ReviewOutcome::Incomplete);

#[tokio::test]
async fn ten_finished_reviews_of_one_pull_request_leave_the_last_ones_sessions_and_transcripts() {
    let f = Fixture::new("[]").await;
    let pulls = Pulls::new(&f);
    let other = Pulls {
        pull_request: Some(PULL_REQUEST + 1),
        ..Pulls::new(&f)
    };
    let elsewhere = Pulls::new(&f);
    let (beside, same_number) = (other.review(1, FINISHED), elsewhere.review(1, FINISHED));
    let mut last = None;
    for round in 1..=10 {
        last = Some(pulls.review(round, FINISHED));
        f.sessions.expire_reviews().await;
    }

    for made in last.unwrap().iter().chain(&beside).chain(&same_number) {
        assert!(kept(&f, made));
    }
    let left = std::fs::read_dir(f.home.path().join("config/projects/-repo"))
        .unwrap()
        .count();
    assert_eq!(left, 6);
}

#[tokio::test]
async fn a_review_that_started_deletes_only_the_sessions_of_an_incomplete_one() {
    let f = Fixture::new("[]").await;
    let pulls = Pulls::new(&f);
    let finished = pulls.review(1, FINISHED);
    let incomplete = pulls.review(2, INCOMPLETE);
    let at = workspace(&f, pulls.project, f.me);
    let running = pulls.put(pulls.session(at, Some(pulls.of(3, "security", None))));
    let _guard = f.sessions.review_running(at);

    f.sessions.expire_reviews().await;

    assert!(finished.iter().all(|made| kept(&f, made)));
    assert!(incomplete.iter().all(|made| !kept(&f, made)));
    assert!(kept(&f, &running));
}

#[tokio::test]
async fn an_incomplete_review_leaves_the_last_finished_one_alone_and_keeps_its_own() {
    let f = Fixture::new("[]").await;
    let pulls = Pulls::new(&f);
    let finished = pulls.review(1, FINISHED);
    let incomplete = pulls.review(2, INCOMPLETE);

    f.sessions.expire_settled().await;

    assert!(
        finished
            .iter()
            .chain(&incomplete)
            .all(|made| kept(&f, made))
    );
}

#[tokio::test]
async fn what_is_left_goes_7_days_after_it_ended() {
    let f = Fixture::new("[]").await;
    let pulls = Pulls::new(&f);
    let no_number = Pulls {
        pull_request: None,
        ..Pulls::new(&f)
    };
    let old = ms(SystemTime::now() - 7 * DAY - Duration::from_secs(60));
    let young = ms(SystemTime::now() - 7 * DAY + Duration::from_secs(600));
    let aged = |of: &Pulls<'_>, since| {
        let at = workspace(&f, of.project, f.me);
        of.put(Session {
            since: Some(since),
            ..of.session(at, Some(of.of(1, "security", FINISHED)))
        })
    };

    let gone = [aged(&pulls, old), aged(&no_number, old)];
    let left = [aged(&Pulls::new(&f), young), aged(&no_number, young)];
    f.sessions.expire_settled().await;

    assert!(gone.iter().all(|made| !kept(&f, made)));
    assert!(left.iter().all(|made| kept(&f, made)));
}

#[tokio::test]
async fn a_session_that_was_never_prompted_goes_once_its_review_ended() {
    let f = Fixture::new("[]").await;
    let pulls = Pulls::new(&f);
    let at = workspace(&f, pulls.project, f.me);
    let _guard = f.sessions.review_running(at);
    let [ended, running] = [FINISHED, None].map(|outcome| {
        put(
            &f,
            f.me,
            false,
            Session {
                conversation: None,
                transcript: None,
                ..pulls.session(at, Some(pulls.of(1, "security", outcome)))
            },
        )
    });

    f.sessions.expire_settled().await;

    assert!(f.record(ended).unwrap().deleted);
    assert!(!f.record(running).unwrap().deleted);
}

#[tokio::test]
async fn each_machine_deletes_only_its_own_sessions_and_learns_of_a_newer_review_from_a_record() {
    let f = Fixture::new("[]").await;
    let pulls = Pulls::new(&f);
    let other = MachineId::random();
    let mine = pulls.review(1, FINISHED);
    let theirs = |round, outcome| {
        let at = workspace(&f, pulls.project, other);
        let body = pulls.session(at, Some(pulls.of(round, "security", outcome)));
        let id = body.id;
        let mut store = f.store.lock().unwrap();
        let version = store.versions().unwrap()[&other] + 1;
        store
            .apply(
                &AnyRecord::Session(Record {
                    owner: other,
                    version,
                    deleted: false,
                    body,
                }),
                other,
            )
            .unwrap();
        id
    };

    let old = theirs(0, FINISHED);
    let untouched = || {
        let record = f.store.lock().unwrap().session(old).unwrap().unwrap();
        !record.deleted
    };
    f.sessions.expire_settled().await;
    assert!(mine.iter().all(|made| kept(&f, made)));
    assert!(untouched());

    theirs(2, FINISHED);
    f.sessions.expire_settled().await;
    assert!(mine.iter().all(|made| !kept(&f, made)));
    assert!(untouched());
}

#[tokio::test]
async fn a_session_a_person_has_open_is_deleted_when_it_ends() {
    let mut f = Fixture::new("- hook: {event: SessionStart}\n- wait_input\n").await;
    held_login(&mut f, None);
    let pulls = Pulls {
        config: account(&f, EMAIL, AccountStatus::Ready).directory.into(),
        ..Pulls::new(&f)
    };
    let [open, _] = pulls.review(1, FINISHED);
    let worktree = f.worktree.path().to_path_buf();
    let restored = |_, _| async { Ok::<Result<(), String>, SessionError>(Ok(())) };
    let before = f.record(open.id).unwrap().body;
    let sessions = &f.sessions;
    let started = f
        .sessions
        .unsettle(open.id, restored, |resume| async move {
            sessions.start_resumed(&worktree, &resume).await
        })
        .await;
    assert!(matches!(started, Ok(Unsettled::Started(_))), "{started:?}");
    assert!(open.transcript.exists());
    let new = f
        .store
        .lock()
        .unwrap()
        .sessions_of(f.me)
        .unwrap()
        .into_iter()
        .find(|record| record.body.resumed_from == Some(open.id))
        .unwrap()
        .body;
    assert_eq!(new.review, before.review);

    let second = pulls.review(2, FINISHED);
    f.sessions.expire_reviews().await;
    assert!(!f.record(new.id).unwrap().deleted);
    assert!(open.transcript.exists());

    f.enter(new.id).await;
    until("the resumed session to end", || {
        f.record(new.id).is_some_and(|r| r.body.state.is_ended()) && f.files_gone(new.id)
    })
    .await;
    f.sessions.expire_reviews().await;

    assert!(f.record(new.id).unwrap().deleted);
    assert!(!open.transcript.exists());
    assert!(second.iter().all(|made| kept(&f, made)));
}

#[tokio::test]
async fn a_resume_waits_for_its_review_to_end() {
    let f = Fixture::new("[]").await;
    let pulls = Pulls::new(&f);
    let at = workspace(&f, pulls.project, f.me);
    let guard = f.sessions.review_running(at);
    let made = pulls.put(pulls.session(at, Some(pulls.of(1, "checker", None))));
    let refused: Result<_, SessionError> = f
        .sessions
        .unsettle(
            made.id,
            |_, _| async { panic!("nothing is restored") },
            |_| async { panic!("nothing is started") },
        )
        .await;

    let Ok(Unsettled::Unrestored(why)) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!(why, STILL_RUNNING);
    f.sessions.expire_reviews().await;
    assert!(kept(&f, &made));
    assert_eq!(
        f.record(made.id).unwrap().body.review.unwrap().outcome,
        None
    );

    guard.ended(ReviewOutcome::Finished).await;

    assert_eq!(
        f.record(made.id).unwrap().body.review.unwrap().outcome,
        FINISHED
    );
}

#[tokio::test]
async fn a_review_no_one_runs_any_more_is_incomplete_and_its_outcome_never_changes() {
    let f = Fixture::new("[]").await;
    let pulls = Pulls::new(&f);
    let at = workspace(&f, pulls.project, f.me);
    drop(f.sessions.review_running(at));
    let [forsaken, finished] = [None, FINISHED]
        .map(|outcome| pulls.put(pulls.session(at, Some(pulls.of(1, "security", outcome)))));

    f.sessions.expire_settled().await;
    f.sessions
        .review_running(at)
        .ended(ReviewOutcome::Finished)
        .await;

    let outcome = |made: &Made| f.record(made.id).unwrap().body.review.unwrap().outcome;
    assert_eq!(outcome(&forsaken), INCOMPLETE);
    assert_eq!(outcome(&finished), FINISHED);
}

#[tokio::test]
async fn rounds_count_up_from_the_records_and_from_those_not_yet_written() {
    let f = Fixture::new("[]").await;
    let pulls = Pulls::new(&f);
    let next = |number| f.sessions.next_round(pulls.project, number);
    assert_eq!(next(PULL_REQUEST).await.unwrap(), 1);
    assert_eq!(next(PULL_REQUEST).await.unwrap(), 2);
    assert_eq!(next(PULL_REQUEST + 1).await.unwrap(), 1);

    for round in 1..=5 {
        pulls.review(round, FINISHED);
    }
    f.sessions.expire_reviews().await;

    assert_eq!(next(PULL_REQUEST).await.unwrap(), 6);
}

#[tokio::test]
async fn a_build_and_a_persons_own_session_keep_their_transcripts() {
    let f = Fixture::new("[]").await;
    let pulls = Pulls::new(&f);
    let at = workspace(&f, pulls.project, f.me);
    let old = ms(SystemTime::now() - 8 * DAY);
    let person = pulls.put(pulls.session(at, None));
    let aged = pulls.put(Session {
        since: Some(old),
        ..pulls.session(at, None)
    });
    let build = pulls.put(Session {
        run: Some(RunId::new("owner/repo", 1, 1).unwrap()),
        since: Some(old),
        ..pulls.session(at, None)
    });
    pulls.review(1, FINISHED);
    pulls.review(2, FINISHED);

    f.sessions.expire_settled().await;

    assert!(kept(&f, &person));
    assert!(aged.transcript.exists());
    assert!(build.transcript.exists());
}

#[tokio::test]
async fn a_council_seat_keeps_its_transcript_when_reviews_finish_when_it_expires_and_when_forgotten()
 {
    let f = Fixture::new("[]").await;
    let pulls = Pulls::new(&f);
    let at = workspace(&f, pulls.project, f.me);
    let old = ms(SystemTime::now() - 8 * DAY);
    let seat = |provider, since| {
        pulls.put(Session {
            name: Some("correctness".into()),
            provider,
            since: Some(since),
            ..pulls.session(at, None)
        })
    };
    for provider in [Provider::Claude, Provider::Codex] {
        let (new, aged) = (seat(provider, ms(SystemTime::now())), seat(provider, old));
        pulls.review(1, FINISHED);
        pulls.review(2, FINISHED);

        f.sessions.expire_settled().await;

        assert!(kept(&f, &new), "{provider:?}");
        assert!(f.record(aged.id).unwrap().deleted, "{provider:?}");
        assert!(aged.transcript.exists(), "{provider:?}");

        let forgot = f.sessions.forget_settled(new.id).await.unwrap();

        assert_eq!(forgot, Forgot::Done, "{provider:?}");
        assert!(f.record(new.id).unwrap().deleted, "{provider:?}");
        assert!(new.transcript.exists(), "{provider:?}");
    }
}

#[tokio::test]
async fn a_transcript_of_another_session_is_left_when_a_reviews_record_names_it() {
    let f = Fixture::new("[]").await;
    let pulls = Pulls::new(&f);
    let at = workspace(&f, pulls.project, f.me);
    let person = pulls.put(pulls.session(at, None));
    let theirs = f.record(person.id).unwrap().body;
    let names_its_path = Session {
        transcript: theirs.transcript.clone(),
        ..pulls.session(at, Some(pulls.of(1, "security", FINISHED)))
    };
    let has_its_conversation = Session {
        conversation: theirs.conversation.clone(),
        transcript: theirs.transcript.clone(),
        ..pulls.session(at, Some(pulls.of(1, "checker", FINISHED)))
    };
    let ids = [names_its_path, has_its_conversation].map(|body| pulls.put(body).id);
    pulls.review(2, FINISHED);

    f.sessions.expire_reviews().await;

    assert!(person.transcript.exists());
    assert!(kept(&f, &person));
    for id in ids {
        assert!(f.record(id).unwrap().deleted);
    }
}

#[tokio::test]
async fn forgetting_a_reviews_session_deletes_its_transcript_and_forgetting_a_persons_own_does_not()
{
    let f = Fixture::new("[]").await;
    let pulls = Pulls::new(&f);
    let at = workspace(&f, pulls.project, f.me);
    let person = pulls.put(pulls.session(at, None));
    let [persona, _] = pulls.review(1, FINISHED);

    for id in [person.id, persona.id] {
        assert_eq!(f.sessions.forget_settled(id).await.unwrap(), Forgot::Done);
        assert!(f.record(id).unwrap().deleted);
    }

    assert!(person.transcript.exists());
    assert!(!persona.transcript.exists());
}

mod a_transcript_that_cannot_be_deleted_now {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn readable(made: &Made, yes: bool) {
        let mode = if yes { 0o600 } else { 0o000 };
        std::fs::set_permissions(&made.transcript, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn ended_days_ago(pulls: &Pulls<'_>, days: u32) -> Made {
        let at = workspace(pulls.f, pulls.project, pulls.f.me);
        pulls.put(Session {
            since: Some(ms(SystemTime::now() - days * DAY)),
            ..pulls.session(at, Some(pulls.of(1, "security", FINISHED)))
        })
    }

    #[tokio::test]
    async fn keeps_its_record_until_a_later_pass_deletes_both() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let [stuck, beside] = pulls.review(1, FINISHED);
        pulls.review(2, FINISHED);
        readable(&stuck, false);

        f.sessions.expire_reviews().await;
        assert!(kept(&f, &stuck));
        assert!(!kept(&f, &beside));

        readable(&stuck, true);
        f.sessions.expire_reviews().await;
        assert!(!kept(&f, &stuck));
    }

    #[tokio::test]
    async fn fails_a_forget_which_works_when_it_is_asked_again() {
        let f = Fixture::new("[]").await;
        let [stuck, _] = Pulls::new(&f).review(1, FINISHED);
        readable(&stuck, false);

        let refused = f.sessions.forget_settled(stuck.id).await.unwrap_err();
        assert!(kept(&f, &stuck));
        let said = refused.to_string();
        assert!(said.contains("its transcript was not deleted"), "{said}");
        assert!(!said.contains("-repo"), "{said}");

        readable(&stuck, true);
        let forgot = f.sessions.forget_settled(stuck.id).await.unwrap();
        assert_eq!(forgot, Forgot::Done);
        assert!(!kept(&f, &stuck));
    }

    #[tokio::test]
    async fn holds_its_record_for_30_days_and_no_longer() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let [held, given_up] = [29, 30].map(|days| ended_days_ago(&pulls, days));
        for made in [&held, &given_up] {
            readable(made, false);
        }

        f.sessions.expire_reviews().await;

        assert!(kept(&f, &held));
        assert!(f.record(given_up.id).unwrap().deleted);
        assert!(given_up.transcript.exists());
    }

    #[tokio::test]
    async fn does_not_take_the_place_of_one_that_can_be() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let made: Vec<Made> = (0..=DELETED_A_PASS)
            .map(|_| ended_days_ago(&pulls, 8))
            .collect();
        for one in &made {
            readable(one, false);
        }
        let order = f.store.lock().unwrap().sessions_of(f.me).unwrap();
        let last = made
            .iter()
            .find(|one| one.id == order.last().unwrap().body.id)
            .unwrap();
        readable(last, true);

        f.sessions.expire_reviews().await;

        assert!(!kept(&f, last));
        assert_eq!(
            made.iter().filter(|one| kept(&f, one)).count(),
            DELETED_A_PASS
        );
    }

    #[tokio::test]
    async fn one_pass_fails_at_most_its_share_and_the_next_starts_with_the_untried() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let mut made: Vec<Made> = (0..=FAILED_A_PASS)
            .map(|_| ended_days_ago(&pulls, 8))
            .collect();
        let order = f.store.lock().unwrap().sessions_of(f.me).unwrap();
        let place = |id| order.iter().position(|record| record.body.id == id);
        made.sort_by_key(|one| place(one.id));
        let last = made.pop().unwrap();
        for one in &made {
            readable(one, false);
        }

        f.sessions.expire_reviews().await;
        assert!(kept(&f, &last));

        f.sessions.expire_reviews().await;
        assert!(!kept(&f, &last));
        assert!(made.iter().all(|one| kept(&f, one)));
    }

    #[tokio::test]
    async fn one_pass_still_deletes_at_most_its_share() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let made: Vec<Made> = (0..=DELETED_A_PASS)
            .map(|_| ended_days_ago(&pulls, 8))
            .collect();

        f.sessions.expire_reviews().await;

        assert_eq!(made.iter().filter(|one| kept(&f, one)).count(), 1);
    }
}

mod the_conversations_a_pass_read {
    use super::*;
    use crate::store::Op;

    #[tokio::test]
    async fn serve_every_deletion_without_reading_all_sessions_again() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let due = [pulls.review(1, FINISHED), pulls.review(2, FINISHED)];
        let mut held = f.sessions.conversations().await.unwrap();
        f.store.lock().unwrap().fail(Op::SessionsOf, 1);

        for made in due.iter().flatten() {
            let deleted = f.sessions.delete_review_session(made.id, &mut held).await;
            assert!(deleted.unwrap());
        }

        assert_eq!(f.store.lock().unwrap().failing(Op::SessionsOf), 1);
        f.store.lock().unwrap().clear_faults();
        assert!(due.iter().flatten().all(|made| !kept(&f, made)));
    }

    #[tokio::test]
    async fn learn_of_a_session_that_took_or_left_one_since() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let [taken, left] = pulls.review(1, FINISHED);
        let at = workspace(&f, pulls.project, f.me);
        let named = |made: &Made| f.record(made.id).unwrap().body.conversation;
        let sharer = Session {
            conversation: named(&left),
            ..pulls.session(at, None)
        };
        put(&f, f.me, false, sharer.clone());
        let mut held = f.sessions.conversations().await.unwrap();
        put(
            &f,
            f.me,
            false,
            Session {
                conversation: named(&taken),
                ..sharer
            },
        );

        for made in [&taken, &left] {
            let deleted = f.sessions.delete_review_session(made.id, &mut held).await;
            assert!(deleted.unwrap());
        }

        assert!(taken.transcript.exists());
        assert!(!left.transcript.exists());
    }

    #[tokio::test]
    async fn delete_nothing_when_what_changed_since_cannot_be_read() {
        let f = Fixture::new("[]").await;
        let [made, _] = Pulls::new(&f).review(1, FINISHED);
        let mut held = f.sessions.conversations().await.unwrap();
        f.store.lock().unwrap().fail(Op::Since, 1);

        let refused = f.sessions.delete_review_session(made.id, &mut held).await;

        assert!(refused.is_err());
        assert!(kept(&f, &made));
    }

    #[tokio::test]
    async fn serve_a_pass_and_a_forget_past_newer_records_that_cannot_be_read() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let [passed, forgotten] = pulls.review(1, FINISHED);
        let mut held = f.sessions.conversations().await.unwrap();
        let at = workspace(&f, pulls.project, f.me);
        let unreadable = pulls.put(pulls.session(at, None));
        let newest = workspace(&f, pulls.project, f.me);
        super::super::unsettled_expiry::spoil(&f, "session", &unreadable.id.to_string());
        super::super::unsettled_expiry::spoil_the_workspace(&f, newest);

        let deleted = f.sessions.delete_review_session(passed.id, &mut held).await;
        let forgot = f.sessions.forget_settled(forgotten.id).await;

        assert!(deleted.unwrap());
        assert_eq!(forgot.unwrap(), Forgot::Done);
        assert!([&passed, &forgotten].iter().all(|made| !kept(&f, made)));
        assert!(unreadable.transcript.exists());
    }

    #[tokio::test]
    async fn learn_that_a_session_deleted_since_gave_up_its_own() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let [made, _] = pulls.review(1, FINISHED);
        let sharer = sharer(&pulls, &made);
        let mut held = f.sessions.conversations().await.unwrap();
        put(&f, f.me, true, sharer);

        let deleted = f.sessions.delete_review_session(made.id, &mut held).await;

        assert!(deleted.unwrap());
        assert!(!made.transcript.exists());
    }

    fn sharer(pulls: &Pulls<'_>, made: &Made) -> Session {
        let f = pulls.f;
        let sharer = Session {
            conversation: f.record(made.id).unwrap().body.conversation,
            ..pulls.session(workspace(f, pulls.project, f.me), None)
        };
        put(f, f.me, false, sharer.clone());
        sharer
    }

    fn from_a_newer_build(f: &Fixture, id: SessionId) {
        let db = rusqlite::Connection::open(f.data.path().join("foundry.db")).unwrap();
        let changed = db
            .execute(
                "UPDATE records SET record = json_set(record, '$.body.state', 'a-newer-builds') \
                 WHERE kind = 'session' AND id = ?1",
                [id.to_string()],
            )
            .unwrap();
        assert_eq!(changed, 1);
        assert!(f.record(id).is_none());
    }

    #[tokio::test]
    async fn leave_a_transcript_that_a_record_they_cannot_read_names() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let [before, since] = pulls.review(1, FINISHED);
        let [alone, forgotten] = pulls.review(2, FINISHED);
        from_a_newer_build(&f, sharer(&pulls, &before).id);
        from_a_newer_build(&f, sharer(&pulls, &forgotten).id);
        let mut held = f.sessions.conversations().await.unwrap();
        from_a_newer_build(&f, sharer(&pulls, &since).id);

        for made in [&before, &since, &alone] {
            let deleted = f.sessions.delete_review_session(made.id, &mut held).await;
            assert!(deleted.unwrap());
        }
        let forgot = f.sessions.forget_settled(forgotten.id).await;

        assert_eq!(forgot.unwrap(), Forgot::Done);
        assert!(before.transcript.exists());
        assert!(since.transcript.exists());
        assert!(forgotten.transcript.exists());
        assert!(!alone.transcript.exists());
    }

    #[tokio::test]
    async fn leave_it_in_a_whole_pass_too() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let [shared, alone] = pulls.review(1, FINISHED);
        pulls.review(2, FINISHED);
        from_a_newer_build(&f, sharer(&pulls, &shared).id);

        f.sessions.expire_reviews().await;

        assert!(f.record(shared.id).is_none_or(|record| record.deleted));
        assert!(shared.transcript.exists());
        assert!(!kept(&f, &alone));
    }

    #[tokio::test]
    async fn go_by_the_last_record_of_a_session_they_could_not_read_before() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let [made, _] = pulls.review(1, FINISHED);
        let sharer = sharer(&pulls, &made);
        from_a_newer_build(&f, sharer.id);
        let mut held = f.sessions.conversations().await.unwrap();
        put(
            &f,
            f.me,
            false,
            Session {
                conversation: None,
                ..sharer
            },
        );

        let deleted = f.sessions.delete_review_session(made.id, &mut held).await;

        assert!(deleted.unwrap());
        assert!(!made.transcript.exists());
    }
}

mod a_store_that_fails {
    use super::*;
    use crate::store::Op;

    fn outcome(f: &Fixture, made: &Made) -> Option<ReviewOutcome> {
        f.record(made.id).unwrap().body.review.unwrap().outcome
    }

    fn two_running(pulls: &Pulls<'_>) -> (WorkspaceId, [Made; 2]) {
        let at = workspace(pulls.f, pulls.project, pulls.f.me);
        let made = ["security", "checker"]
            .map(|who| pulls.put(pulls.session(at, Some(pulls.of(1, who, None)))));
        (at, made)
    }

    fn fail_one_write(f: &Fixture) {
        f.store.lock().unwrap().fail(Op::Apply("session"), 1);
    }

    #[tokio::test]
    async fn a_finished_reviews_outcome_is_written_again_and_no_pass_calls_it_incomplete() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let (at, made) = two_running(&pulls);
        let guard = f.sessions.review_running(at);
        fail_one_write(&f);

        guard.ended(ReviewOutcome::Finished).await;

        assert_eq!(f.store.lock().unwrap().failing(Op::Apply("session")), 0);
        assert_eq!(
            made.each_ref().map(|one| outcome(&f, one)),
            [None, FINISHED]
        );
        f.sessions.expire_settled().await;
        until("the outcome to be written on both sessions", || {
            made.iter().all(|one| outcome(&f, one).is_some())
        })
        .await;
        assert_eq!(made.each_ref().map(|one| outcome(&f, one)), [FINISHED; 2]);
    }

    #[tokio::test]
    async fn one_session_of_a_broken_off_review_that_fails_leaves_the_other_ended_and_goes_next_pass()
     {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let (_, made) = two_running(&pulls);
        fail_one_write(&f);

        f.sessions.expire_reviews().await;
        assert_eq!(
            made.each_ref().map(|one| outcome(&f, one)),
            [None, INCOMPLETE]
        );

        f.sessions.expire_reviews().await;
        assert_eq!(made.each_ref().map(|one| outcome(&f, one)), [INCOMPLETE; 2]);
    }

    #[tokio::test]
    async fn an_unreadable_workspace_keeps_its_reviews_sessions_and_the_others_still_go() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let unreadable = pulls.review(1, FINISHED);
        let replaced = pulls.review(2, FINISHED);
        let last = pulls.review(3, FINISHED);
        let spoilt = f.record(unreadable[0].id).unwrap().body.workspace;
        super::super::unsettled_expiry::spoil_the_workspace(&f, spoilt);

        f.sessions.expire_reviews().await;

        assert!(unreadable.iter().chain(&last).all(|made| kept(&f, made)));
        assert!(replaced.iter().all(|made| !kept(&f, made)));
        let next = f.sessions.next_round(pulls.project, PULL_REQUEST).await;
        assert_eq!(next.unwrap(), 4);
    }

    #[tokio::test]
    async fn the_newest_reviews_unreadable_workspace_still_counts_its_round() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let [_, _, newest] = [1, 2, 3].map(|round| pulls.review(round, FINISHED));
        let spoilt = f.record(newest[0].id).unwrap().body.workspace;
        super::super::unsettled_expiry::spoil_the_workspace(&f, spoilt);

        let next = |number| f.sessions.next_round(pulls.project, number);

        assert_eq!(next(PULL_REQUEST).await.unwrap(), 4);
        assert_eq!(next(PULL_REQUEST + 1).await.unwrap(), 1);
    }

    #[tokio::test]
    async fn the_newest_review_whose_workspace_has_not_arrived_still_counts_its_round() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        for round in [1, 2] {
            pulls.review(round, FINISHED);
        }
        let missing = WorkspaceId::random();
        pulls.put(pulls.session(missing, Some(pulls.of(3, "security", FINISHED))));
        assert!(
            f.store
                .lock()
                .unwrap()
                .workspace(missing)
                .unwrap()
                .is_none()
        );

        let next = |number| f.sessions.next_round(pulls.project, number);

        assert_eq!(next(PULL_REQUEST).await.unwrap(), 4);
        assert_eq!(next(PULL_REQUEST + 1).await.unwrap(), 1);
    }

    #[tokio::test]
    async fn a_workspace_that_cannot_be_read_yet_leaves_the_seven_days_running() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let replaced = pulls.review(1, FINISHED);
        let last = pulls.review(2, FINISHED);
        let at = workspace(&f, pulls.project, f.me);
        let aged = pulls.put(Session {
            since: Some(ms(SystemTime::now() - 8 * DAY)),
            ..pulls.session(at, Some(pulls.of(3, "security", FINISHED)))
        });
        f.store.lock().unwrap().fail(Op::Workspace, 1);

        f.sessions.expire_reviews().await;

        assert!(!kept(&f, &aged));
        assert!(replaced.iter().chain(&last).all(|made| kept(&f, made)));
    }
}

mod tries_in_one_workspace {
    use super::*;

    const PULLS: u64 = 8;

    fn pair(
        f: &Fixture,
        pull_request: u64,
        outcomes: [Option<ReviewOutcome>; 2],
    ) -> (ProjectId, [Made; 2]) {
        let pulls = Pulls {
            pull_request: Some(pull_request),
            ..Pulls::new(f)
        };
        let at = workspace(f, pulls.project, f.me);
        let made = [(1, outcomes[0]), (2, outcomes[1])].map(|(round, outcome)| {
            pulls.put(pulls.session(at, Some(pulls.of(round, "security", outcome))))
        });
        (pulls.project, made)
    }

    #[tokio::test]
    async fn a_finished_try_replaces_an_incomplete_one_and_counts_as_the_last_round() {
        let f = Fixture::new("[]").await;
        let pairs: Vec<_> = (1..=PULLS)
            .map(|number| (number, pair(&f, number, [INCOMPLETE, FINISHED])))
            .collect();

        f.sessions.expire_reviews().await;

        for (number, (project, [first, second])) in pairs {
            assert!(!kept(&f, &first), "{number}");
            assert!(kept(&f, &second), "{number}");
            assert_eq!(f.sessions.next_round(project, number).await.unwrap(), 3);
        }
    }

    #[tokio::test]
    async fn an_incomplete_try_leaves_the_finished_one_before_it() {
        let f = Fixture::new("[]").await;
        let pairs: Vec<_> = (1..=PULLS)
            .map(|number| (number, pair(&f, number, [FINISHED, INCOMPLETE])))
            .collect();

        f.sessions.expire_reviews().await;

        for (number, (_, made)) in pairs {
            assert!(made.iter().all(|made| kept(&f, made)), "{number}");
        }
    }

    #[tokio::test]
    async fn an_older_try_that_lets_go_late_leaves_the_newer_one_running() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let at = workspace(&f, pulls.project, f.me);
        let made = pulls.put(pulls.session(at, Some(pulls.of(2, "security", None))));
        let outcome = || {
            let held = f.store.lock().unwrap().session(made.id).unwrap().unwrap();
            held.body.review.unwrap().outcome
        };
        let older = f.sessions.review_running(at);
        let newer = f.sessions.review_running(at);

        drop(older);
        f.sessions.expire_reviews().await;
        assert_eq!(outcome(), None);

        drop(newer);
        f.sessions.expire_reviews().await;
        assert_eq!(outcome(), INCOMPLETE);
    }
}

mod what_a_review_found {
    use foundry_proto::record::{ReviewChecked, ReviewEnd};

    use super::*;
    use crate::review_gate::run::Found;
    use crate::sessions::{BROKE_OFF, Judgement};

    fn review_of(f: &Fixture, id: SessionId) -> ReviewSession {
        f.record(id).unwrap().body.review.unwrap()
    }

    #[tokio::test]
    async fn is_written_on_its_own_session_while_the_review_runs() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let at = workspace(&f, pulls.project, f.me);
        let _guard = f.sessions.review_running(at);
        let [persona, checker] = pulls.review(1, None);

        f.sessions.found(persona.id, Found::Findings(2)).await;
        let checked = ReviewChecked {
            kept: 1,
            joined: 1,
            dropped: 0,
        };
        f.sessions.found(checker.id, Found::Checked(checked)).await;

        assert_eq!(
            review_of(&f, persona.id),
            ReviewSession {
                findings: Some(2),
                ..pulls.of(1, "security", None)
            }
        );
        assert_eq!(
            review_of(&f, checker.id),
            ReviewSession {
                checked: Some(checked),
                ..pulls.of(1, "checker", None)
            }
        );
    }

    #[tokio::test]
    async fn is_not_written_on_a_session_that_is_not_a_reviews() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let at = workspace(&f, pulls.project, f.me);
        let own = pulls.put(pulls.session(at, None));
        f.sessions.found(own.id, Found::Findings(2)).await;
        assert_eq!(f.record(own.id).unwrap().body.review, None);
    }

    #[tokio::test]
    async fn and_how_it_ended_are_on_all_its_sessions_and_never_change_after() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let at = workspace(&f, pulls.project, f.me);
        let made = ["security", "checker"]
            .map(|who| pulls.put(pulls.session(at, Some(pulls.of(1, who, None)))));
        let end = ReviewEnd {
            score: Some(4),
            open: Some(2),
            why: None,
        };
        for (outcome, end) in [
            (ReviewOutcome::Finished, end.clone()),
            (ReviewOutcome::Incomplete, ReviewEnd::default()),
        ] {
            let guard = f.sessions.review_running(at);
            guard
                .ended(Judgement {
                    outcome,
                    end: Some(end),
                })
                .await;
        }
        for one in made {
            let review = review_of(&f, one.id);
            assert_eq!(review.outcome, FINISHED);
            assert_eq!(review.end, Some(end.clone()));
        }
    }

    #[tokio::test]
    async fn says_why_a_review_no_one_runs_any_more_is_incomplete() {
        let f = Fixture::new("[]").await;
        let pulls = Pulls::new(&f);
        let [forsaken, _] = pulls.review(1, None);
        f.sessions.expire_reviews().await;
        let review = review_of(&f, forsaken.id);
        assert_eq!(review.outcome, INCOMPLETE);
        assert_eq!(review.end.unwrap().why.as_deref(), Some(BROKE_OFF));
    }
}
