use super::widened_archive::{Widening, moved_on_elsewhere, pr};
use super::*;
use crate::workspaces::tidy::{Here, MERGED_QUIET_FOR, Tidy, UNSHIPPED_QUIET_FOR};

const UNREAD: &str = "Kept: its pull request could not be read";
const OPEN: &str = "Kept: pull request open";
const NOT_ALL_PUSHED: &str = "Kept: merged, but not all of it is pushed";
const NONE_MERGED: &str = "Kept: no merged pull request";

async fn here(t: &Widening, tidy: &Tidy, id: WorkspaceId) -> Here {
    tidy.workspaces
        .why_here(t.factory.clone())
        .await
        .unwrap()
        .into_iter()
        .find(|here| here.id == id)
        .expect("a live workspace is missing")
}

async fn why(t: &Widening, tidy: &Tidy, id: WorkspaceId) -> String {
    here(t, tidy, id).await.reason
}

#[tokio::test]
async fn a_workspace_no_tidy_has_judged_is_quiet() {
    let t = Widening::new();
    let (id, _) = t.unshipped("fresh").await;
    let mut tidy = t.tidy("[]");

    let before = here(&t, &tidy, id).await;
    assert_eq!(before.reason, "Quiet");
    assert_eq!(before.project, t.remote.project);
    assert_eq!(before.name, "fresh");
    assert!(!before.in_use);

    t.quiet(&mut tidy, MERGED_QUIET_FOR - Duration::from_secs(1))
        .await;
    assert_eq!(why(&t, &tidy, id).await, "Quiet");
}

#[tokio::test]
async fn a_factory_workspace_says_the_factory_archives_it_even_in_use() {
    let t = Widening::new();
    let checkout = Checkout::NewBranch {
        base: "main".into(),
        branch: None,
    };
    let id = t
        .setup
        .make(
            &t.remote,
            "built",
            checkout,
            Provision::Own,
            tag(t.remote.project, "o__r__1__1"),
        )
        .await
        .unwrap();
    let worktree = t.setup.workspaces.worktree(id).await.unwrap();
    t.setup.sleeper(id, &worktree).await;
    let tidy = t.tidy("[]");

    let here = here(&t, &tidy, id).await;

    assert_eq!(here.reason, "Factory workspace: the factory archives it");
    assert!(here.in_use);
}

#[tokio::test]
async fn a_busy_terminal_is_in_use_whatever_the_last_tidy_said() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("typing").await;
    let mut tidy = t.tidy("[]");
    t.quiet(&mut tidy, MERGED_QUIET_FOR).await;
    assert_eq!(why(&t, &tidy, id).await, NONE_MERGED);

    t.setup.sleeper(id, &worktree).await;

    let here = here(&t, &tidy, id).await;
    assert_eq!(here.reason, "In use");
    assert!(here.in_use);
}

#[tokio::test]
async fn a_terminal_whose_session_is_at_rest_is_not_in_use() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("resting").await;
    let terminal = t.setup.sleeper(id, &worktree).await;
    t.session(id, terminal, SessionState::Idle);
    let tidy = t.tidy("[]");

    let here = here(&t, &tidy, id).await;

    assert_eq!(here.reason, "Quiet");
    assert!(!here.in_use);
}

#[tokio::test]
async fn a_workspace_with_no_pull_request_says_none_is_merged() {
    let t = Widening::new();
    let (id, _, head) = t.pushed("no request").await;
    let mut tidy = t.tidy("[]");
    t.quiet(&mut tidy, MERGED_QUIET_FOR).await;
    assert_eq!(why(&t, &tidy, id).await, NONE_MERGED);

    let mut closed = t.tidy(&pr("CLOSED", &head));
    t.quiet(&mut closed, MERGED_QUIET_FOR).await;
    assert_eq!(why(&t, &closed, id).await, NONE_MERGED);
    assert!(t.sampled().is_empty());
}

#[tokio::test]
async fn an_open_pull_request_keeps_a_workspace() {
    let t = Widening::new();
    let (id, _, head) = t.pushed("in review").await;
    let mut tidy = t.tidy(&pr("OPEN", &head));

    t.quiet(&mut tidy, MERGED_QUIET_FOR).await;

    assert_eq!(why(&t, &tidy, id).await, OPEN);
    assert!(t.sampled().is_empty());
}

#[tokio::test]
async fn an_open_pull_request_found_only_by_the_branchs_name_keeps_a_workspace() {
    let t = Widening::new();
    let (id, _, later) = moved_on_elsewhere(&t, "behind").await;
    let mut tidy = t.tidy(&pr("OPEN", &later));

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

    assert_eq!(why(&t, &tidy, id).await, OPEN);
    assert!(t.sampled().is_empty());
}

#[tokio::test]
async fn an_open_pull_request_found_only_by_name_is_said_from_the_first_quiet_hour() {
    let t = Widening::new();
    let (fresh, _, later) = moved_on_elsewhere(&t, "fresh").await;
    let (worked, worktree, _) = moved_on_elsewhere(&t, "worked").await;
    let terminal = t.exited(worked, &worktree).await;
    t.session(worked, terminal, SessionState::Finished);
    let mut tidy = t.tidy(&pr("OPEN", &later));

    t.quiet(&mut tidy, MERGED_QUIET_FOR).await;
    assert_eq!(why(&t, &tidy, fresh).await, OPEN);
    assert_eq!(why(&t, &tidy, worked).await, OPEN);

    t.clock.advance(UNSHIPPED_QUIET_FOR);
    tidy.pass().await;
    assert_eq!(why(&t, &tidy, worked).await, OPEN);
    assert!(t.sampled().is_empty());
}

#[tokio::test]
async fn github_not_answering_by_name_stays_out_of_the_sample_while_a_session_has_been_there() {
    let t = Widening::new();
    let (id, worktree, _) = moved_on_elsewhere(&t, "worked").await;
    let terminal = t.exited(id, &worktree).await;
    t.session(id, terminal, SessionState::Finished);
    let mut tidy = t.tidy("not json");

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

    assert_eq!(why(&t, &tidy, id).await, UNREAD);
    assert!(t.sampled().is_empty());
    assert!(t.live(id));
}

#[tokio::test]
async fn a_merged_pull_request_with_work_never_pushed_says_so() {
    let t = Widening::new();
    let (id, worktree, head) = t.pushed("moved on").await;
    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "mine"]);
    let mut tidy = t.tidy(&pr("MERGED", &head));

    t.quiet(&mut tidy, MERGED_QUIET_FOR).await;

    assert_eq!(why(&t, &tidy, id).await, NOT_ALL_PUSHED);
    assert!(t.sampled().is_empty());
}

#[tokio::test]
async fn an_open_pull_request_comes_before_a_merged_one_not_all_pushed() {
    let t = Widening::new();
    let (id, worktree, head) = t.pushed("twice").await;
    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "mine"]);
    let merged = pr("MERGED", &head);
    let open = pr("OPEN", &"f".repeat(40));
    let both = format!(
        "[{},{}]",
        merged.trim_matches(['[', ']']),
        open.trim_matches(['[', ']'])
    );
    let mut tidy = t.tidy(&both);

    t.quiet(&mut tidy, MERGED_QUIET_FOR).await;

    assert_eq!(why(&t, &tidy, id).await, OPEN);
}

#[tokio::test]
async fn github_not_answering_keeps_a_workspace_from_its_first_quiet_hour() {
    let t = Widening::new();
    let (id, _, _) = t.pushed("unanswered").await;
    let mut tidy = t.tidy("not json");

    t.quiet(&mut tidy, MERGED_QUIET_FOR).await;
    assert_eq!(why(&t, &tidy, id).await, UNREAD);
    assert!(t.sampled().is_empty());

    t.clock.advance(UNSHIPPED_QUIET_FOR);
    tidy.pass().await;
    assert_eq!(why(&t, &tidy, id).await, UNREAD);
    assert_eq!(
        t.sampled()[0].reason,
        WorkspaceError::PullRequestUnknown("unanswered".into()).to_string()
    );
}

#[tokio::test]
async fn a_worktree_git_cannot_read_keeps_a_workspace_from_its_first_quiet_hour() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("unreadable").await;
    let mut tidy = t.tidy("[]");
    tidy.pass().await;
    std::fs::write(worktree.join(".git"), "not a worktree").unwrap();

    t.clock.advance(MERGED_QUIET_FOR);
    tidy.pass().await;
    assert_eq!(why(&t, &tidy, id).await, UNREAD);
    assert!(t.sampled().is_empty());

    t.clock.advance(UNSHIPPED_QUIET_FOR);
    tidy.pass().await;
    assert_eq!(why(&t, &tidy, id).await, UNREAD);
    assert_eq!(t.sampled().len(), 1);
}

#[tokio::test]
async fn an_archive_refused_after_a_quiet_day_says_what_the_sample_says() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("holding").await;
    git(
        &worktree,
        &["commit", "-q", "--allow-empty", "-m", "a private subject"],
    );
    let mut tidy = t.tidy("[]");

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

    let sampled = t.sampled();
    assert_eq!(sampled.len(), 1);
    let reason = why(&t, &tidy, id).await;
    assert_eq!(reason, format!("Kept: {}", sampled[0].reason));
    assert!(reason.contains("unpushed commits"), "{reason}");
    assert!(!reason.contains("private subject"), "{reason}");
}

#[tokio::test]
async fn a_merged_workspace_held_by_an_ignored_file_names_it_and_stays_out_of_the_sample() {
    let t = Widening::new();
    let (id, worktree, head) = t.pushed("secrets").await;
    std::fs::write(worktree.join(".env"), "mine").unwrap();
    let mut tidy = t.tidy(&pr("MERGED", &head));

    t.quiet(&mut tidy, MERGED_QUIET_FOR).await;

    assert_eq!(
        why(&t, &tidy, id).await,
        "Kept: it holds files git ignores that no tool is known to make again: .env"
    );
    assert!(t.sampled().is_empty());

    std::fs::remove_file(worktree.join(".env")).unwrap();
    tidy.pass().await;
    assert!(!t.live(id));
    assert!(
        tidy.workspaces
            .why_here(t.factory.clone())
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_merged_workspaces_refusal_is_redacted() {
    let t = Widening::new();
    let (id, worktree, head) = t.pushed("keyed").await;
    let key = format!("fsk_{}", "k".repeat(43));
    std::fs::write(worktree.join(&key), "mine").unwrap();
    let mut tidy = t.tidy(&pr("MERGED", &head));

    t.quiet(&mut tidy, MERGED_QUIET_FOR).await;

    assert_eq!(
        why(&t, &tidy, id).await,
        "Kept: archive refused: uncommitted files ***"
    );
}

#[tokio::test]
async fn a_refusal_naming_many_files_is_cut_as_the_sample_cuts_it() {
    let t = Widening::new();
    let (merged, ignoring, head) = t.pushed("ignoring").await;
    let (unshipped, dirty) = t.unshipped("dirty").await;
    for n in 0..100 {
        let folder = ignoring.join(format!("é{n}"));
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join(".env"), "mine").unwrap();
        std::fs::write(dirty.join(format!("é{n}.txt")), "mine").unwrap();
    }
    let mut tidy = t.tidy(&pr("MERGED", &head));

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

    for (id, starts) in [
        (merged, "Kept: it holds files git ignores"),
        (unshipped, "Kept: archive refused: uncommitted files"),
    ] {
        let reason = why(&t, &tidy, id).await;
        assert!(reason.starts_with(starts), "{reason}");
        assert!(reason.ends_with('…'), "{reason}");
        assert!(reason.len() <= "Kept: ".len() + 240, "{}", reason.len());
    }
    let sampled = t.sampled();
    assert_eq!(sampled.len(), 1);
    assert_eq!(
        why(&t, &tidy, unshipped).await,
        format!("Kept: {}", sampled[0].reason)
    );
}

#[tokio::test]
async fn a_key_that_straddles_the_cut_is_hidden_before_the_refusal_is_cut() {
    let t = Widening::new();
    let (merged, keyed, head) = t.pushed("keyed").await;
    let (unshipped, dirty) = t.unshipped("dirty").await;
    let key = format!("fsk_{}", "k".repeat(43));
    for name in ["a".repeat(185), key.clone(), "z".repeat(60)] {
        std::fs::write(keyed.join(&name), "mine").unwrap();
        std::fs::write(dirty.join(&name), "mine").unwrap();
    }
    let mut tidy = t.tidy(&pr("MERGED", &head));

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

    let whole = format!(
        "archive refused: uncommitted files {}, {key}",
        "a".repeat(185)
    );
    let starts = whole.find(&key).unwrap();
    assert!(starts + "fsk_".len() < 237 && 237 < whole.len(), "{starts}");
    for id in [merged, unshipped] {
        let reason = why(&t, &tidy, id).await;
        assert!(
            reason.starts_with(&format!("Kept: {}***", &whole[..starts])),
            "{reason}"
        );
        assert!(reason.ends_with('…'), "{reason}");
        assert!(!reason.contains("fsk_"), "{reason}");
        assert!(reason.len() <= "Kept: ".len() + 240, "{}", reason.len());
    }
    let sampled = t.sampled();
    assert_eq!(sampled.len(), 1);
    assert!(!sampled[0].reason.contains("fsk_"), "{}", sampled[0].reason);
}

#[tokio::test]
async fn a_tidy_that_cannot_read_the_store_leaves_the_last_reasons() {
    let t = Widening::new();
    let (id, _, head) = t.pushed("in review").await;
    let mut tidy = t.tidy(&pr("OPEN", &head));
    t.quiet(&mut tidy, MERGED_QUIET_FOR).await;
    assert_eq!(why(&t, &tidy, id).await, OPEN);

    let db = rusqlite::Connection::open(t.setup.data.path().join("foundry.db")).unwrap();
    db.execute_batch("ALTER TABLE records RENAME TO hidden")
        .unwrap();
    assert!(tidy.workspaces.why_here(t.factory.clone()).await.is_err());
    tidy.pass().await;
    db.execute_batch("ALTER TABLE hidden RENAME TO records")
        .unwrap();

    assert_eq!(why(&t, &tidy, id).await, OPEN);
}

#[tokio::test]
async fn a_reason_lasts_until_the_next_tidy_no_longer_judges_the_workspace() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("back at it").await;
    let mut tidy = t.tidy("[]");
    t.quiet(&mut tidy, MERGED_QUIET_FOR).await;
    assert_eq!(why(&t, &tidy, id).await, NONE_MERGED);

    t.exited(id, &worktree).await;
    assert_eq!(why(&t, &tidy, id).await, NONE_MERGED);
    tidy.pass().await;
    assert_eq!(why(&t, &tidy, id).await, "Quiet");
}

#[tokio::test]
async fn another_machines_workspaces_are_not_answered() {
    let t = Widening::new();
    let (id, _) = t.unshipped("mine").await;
    let mut theirs = t.setup.record(id).unwrap();
    let other = MachineId::random();
    theirs.owner = other;
    theirs.body.id = WorkspaceId::random();
    t.setup
        .store
        .lock()
        .unwrap()
        .apply(&AnyRecord::Workspace(theirs), other)
        .unwrap();
    let tidy = t.tidy("[]");

    let answered = tidy.workspaces.why_here(t.factory.clone()).await.unwrap();

    assert_eq!(answered.iter().map(|h| h.id).collect::<Vec<_>>(), [id]);
}
