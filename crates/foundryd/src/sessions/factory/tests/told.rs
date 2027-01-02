use super::director_thread::{council, gate, mark, started};
use super::*;
use crate::sessions::state::{Event, Hook};
use crate::sessions::told::{Heard, Tell};
use crate::terminals::Typed;

const MARKED: &str = "From the Director, for a person's message\n\nDo you still need the branch?";

const STARTED: &str = "- hook: {event: SessionStart}\n";

const READY: &str = "\
- hook: {event: SessionStart}
- wait_prompt
- stop: {last_assistant_message: ready}
";

fn answering(opening: &str, answer: &str) -> String {
    format!(
        "{opening}- wait_prompt
- stop: {{last_assistant_message: \"{answer}\"}}
- wait_prompt
- stop: {{last_assistant_message: \"a later turn\"}}
- wait_input
"
    )
}

fn ask(session: SessionId) -> Tell {
    Tell {
        key: "00000000-0000-0000-0000-000000000001-4-0".into(),
        session,
        text: MARKED.into(),
        answer: true,
        send: true,
    }
}

async fn tell(f: &Fx, ask: &Tell) -> Heard {
    f.sessions.tell(ask.clone()).await.unwrap()
}

async fn heard(f: &Fx, ask: &Tell, done: impl Fn(&Heard) -> bool) -> Heard {
    let deadline = Instant::now() + WAIT;
    loop {
        let heard = tell(f, ask).await;
        if done(&heard) {
            return heard;
        }
        assert!(Instant::now() < deadline, "still {heard:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn idle(f: &Fx, id: SessionId) {
    until("the session to be idle", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;
}

async fn typed(f: &Fx, id: SessionId, keys: &'static str) {
    let keys = Typed::Input(bytes::Bytes::from_static(keys.as_bytes()));
    f.terminals
        .type_into(f.terminal_of(id), None, keys)
        .await
        .unwrap();
}

fn prompts(shown: &str) -> Vec<String> {
    shown
        .lines()
        .filter_map(|line| line.trim_end().strip_prefix("PROMPT="))
        .map(str::to_owned)
        .collect()
}

fn is_answered(heard: &Heard) -> bool {
    matches!(heard, Heard::Answered(_))
}

#[tokio::test]
async fn a_factory_session_s_next_turn_is_the_answer_and_the_message_is_typed_once() {
    let f = Fx::new(&answering(READY, "yes, until Friday")).await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;
    let ask = ask(id);

    let heard = heard(&f, &ask, is_answered).await;

    assert_eq!(heard, Heard::Answered("yes, until Friday".into()));
    f.type_keys(id, b"next\n".to_vec()).await;
    f.until_turn(id, 3, 3).await;
    assert_eq!(tell(&f, &ask).await, heard);
    let shown = f.shown(id, |seen| prompts(seen).len() >= 3).await;
    assert_eq!(
        prompts(&shown)[1..],
        [serde_json::json!(MARKED).to_string(), "\"next\"".to_owned()]
    );
}

#[tokio::test]
async fn a_person_s_own_session_is_told_and_answers() {
    let f = Fx::new(&answering(STARTED, "it is mine")).await;
    let id = f
        .sessions
        .start(WorkspaceId::random(), f.worktree.path(), MODEL)
        .await
        .unwrap();
    idle(&f, id).await;

    let heard = heard(&f, &ask(id), is_answered).await;

    assert_eq!(heard, Heard::Answered("it is mine".into()));
    let shown = f.shown(id, |seen| !prompts(seen).is_empty()).await;
    assert_eq!(prompts(&shown), [serde_json::json!(MARKED).to_string()]);
}

#[tokio::test]
async fn a_message_that_wants_no_answer_is_sent_and_no_more() {
    let f = Fx::new(&answering(READY, "unasked")).await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;
    let ask = Tell {
        answer: false,
        ..ask(id)
    };

    heard(&f, &ask, |heard| *heard == Heard::Sent).await;
    f.until_turn(id, 2, 2).await;

    assert_eq!(tell(&f, &ask).await, Heard::Sent);
}

#[tokio::test]
async fn a_working_session_is_told_when_it_is_next_idle() {
    let f = Fx::new(&format!(
        "{READY}- hook: {{event: UserPromptSubmit}}
- wait_input
- stop: {{last_assistant_message: \"the work\"}}
- wait_prompt
- stop: {{last_assistant_message: \"the answer\"}}
- wait_input
"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 2).await;
    let ask = ask(id);

    assert_eq!(
        tell(&f, &ask).await,
        Heard::Waiting("The session is working.".into())
    );
    f.type_keys(id, b"go on\n".to_vec()).await;

    assert_eq!(
        heard(&f, &ask, is_answered).await,
        Heard::Answered("the answer".into())
    );
}

#[tokio::test]
async fn a_half_typed_line_is_never_joined_to_a_message() {
    let f = Fx::new(&answering(STARTED, "the person's turn")).await;
    let id = f
        .sessions
        .start(WorkspaceId::random(), f.worktree.path(), MODEL)
        .await
        .unwrap();
    idle(&f, id).await;
    let ask = ask(id);

    let held = Heard::Waiting("A person has typed into the session and not sent it yet.".into());
    typed(&f, id, "half a li").await;
    for _ in 0..3 {
        assert_eq!(tell(&f, &ask).await, held);
    }
    typed(&f, id, "ne\r").await;

    assert_eq!(
        heard(&f, &ask, is_answered).await,
        Heard::Answered("a later turn".into())
    );
    let shown = f.shown(id, |seen| prompts(seen).len() >= 2).await;
    assert_eq!(
        prompts(&shown),
        [
            "\"half a line\"".to_owned(),
            serde_json::json!(MARKED).to_string()
        ]
    );
}

#[tokio::test]
async fn a_message_that_was_dropped_while_it_waited_is_never_typed() {
    let f = Fx::new(&answering(READY, "no")).await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;
    let ask = ask(id);
    typed(&f, id, "half").await;
    let late = Tell {
        send: false,
        ..ask.clone()
    };

    assert!(matches!(tell(&f, &late).await, Heard::Waiting(_)));
    typed(&f, id, " done\r").await;
    f.until_turn(id, 2, 2).await;

    assert_eq!(tell(&f, &ask).await, Heard::Dropped);
    assert_eq!(tell(&f, &late).await, Heard::Dropped);
    assert_eq!(f.turn_of(id).unwrap().prompts, 2);
}

#[tokio::test]
async fn after_a_restart_a_message_is_not_typed_again_and_its_answer_is_read() {
    let mut f = Fx::new(&format!(
        "{READY}- wait_prompt
- wait_input
- stop: {{last_assistant_message: \"after the restart\"}}
- wait_input
"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;
    let ask = ask(id);
    heard(&f, &ask, |heard| *heard == Heard::Sent).await;

    f.restart().await;

    assert_eq!(tell(&f, &ask).await, Heard::Sent);
    f.type_keys(id, b"\n".to_vec()).await;
    assert_eq!(
        heard(&f, &ask, is_answered).await,
        Heard::Answered("after the restart".into())
    );
    assert_eq!(f.turn_of(id).unwrap().prompts, 2);
}

#[tokio::test]
async fn a_known_secret_in_an_answer_is_hidden_and_not_kept() {
    let f = Fx::new(&answering(READY, &format!("the token is {TOKEN} here"))).await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;

    let Heard::Answered(said) = heard(&f, &ask(id), is_answered).await else {
        unreachable!()
    };

    assert!(!said.contains(TOKEN), "{said}");
    assert!(
        said.starts_with("the token is ") && said.ends_with(" here"),
        "{said}"
    );
    let folder = f.sessions_dir().join(id.to_string()).join("told");
    for file in std::fs::read_dir(folder).unwrap() {
        let kept = std::fs::read_to_string(file.unwrap().path()).unwrap();
        assert!(!kept.contains(TOKEN), "{kept}");
    }
}

#[tokio::test]
async fn a_session_that_judges_or_is_the_director_s_own_is_refused_and_types_nothing() {
    let f = Fx::new(&answering(READY, "never")).await;
    let project = ProjectId::random();
    let (ws, tree) = (WorkspaceId::random, f.worktree.path());
    let review = f
        .sessions
        .start_review_session(ws(), tree, gate(project), None, f.line())
        .await
        .unwrap();
    let ruling = f
        .sessions
        .start_arbiter_session(ws(), tree, started(project), f.line())
        .await
        .unwrap();
    let release = f
        .sessions
        .start_release_manager_session(ws(), tree, started(project), f.line())
        .await
        .unwrap();
    let seat = f
        .sessions
        .start_council_session(ws(), tree, council(project), f.line())
        .await
        .unwrap();
    let draft = f
        .sessions
        .start_director_session(ws(), tree, started(project), f.line())
        .await
        .unwrap();
    for (id, reason) in [
        (review, "That is a review session. No message reaches it."),
        (ruling, "That is a ruling session. No message reaches it."),
        (
            release,
            "That is a Release Manager session. No message reaches it.",
        ),
        (seat, "That is a council session. No message reaches it."),
        (
            draft,
            "That is one of the Director's own sessions. No message reaches it.",
        ),
    ] {
        f.until_turn(id, 1, 1).await;
        assert_eq!(tell(&f, &ask(id)).await, Heard::Refused(reason.into()));
        assert_eq!(f.turn_of(id).unwrap().prompts, 1);
    }
}

#[tokio::test]
async fn a_factory_session_whose_mark_names_no_kind_is_refused() {
    let mut f = Fx::new(&answering(READY, "never")).await;
    let project = ProjectId::random();
    let id = f.start_factory(WorkspaceId::random(), project).await;
    f.until_turn(id, 1, 1).await;
    mark(&f, id, &project.to_string());
    f.restart().await;

    assert_eq!(
        tell(&f, &ask(id)).await,
        Heard::Refused(
            "Foundry cannot tell what that session is for. No message reaches it.".into()
        )
    );
}

#[tokio::test]
async fn an_ended_session_and_an_unusable_key_are_refused() {
    let f = Fx::new("- hook: {event: SessionStart}\n- exit: 0\n").await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    until("the session to end", || {
        f.state(id).is_some_and(SessionState::is_ended)
    })
    .await;

    assert_eq!(
        tell(&f, &ask(id)).await,
        Heard::Refused("That session has ended.".into())
    );
    let escape = Tell {
        key: "../../x".into(),
        ..ask(id)
    };
    assert_eq!(
        tell(&f, &escape).await,
        Heard::Refused("The message has no usable key.".into())
    );
}

#[tokio::test]
async fn a_session_that_ends_before_it_answers_leaves_the_answer_unknown() {
    let f = Fx::new(&format!(
        "{READY}- wait_prompt\n- sleep_ms: 300\n- exit: 0\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;
    let ask = ask(id);

    let heard = heard(&f, &ask, |heard| matches!(heard, Heard::Unsure(_))).await;

    assert_eq!(
        heard,
        Heard::Unsure("The session ended before it answered.".into())
    );
}

async fn own(script: &str) -> (Fx, SessionId) {
    let f = Fx::new(script).await;
    let id = f
        .sessions
        .start(WorkspaceId::random(), f.worktree.path(), MODEL)
        .await
        .unwrap();
    (f, id)
}

async fn waits_for_the_person(f: &Fx, id: SessionId) {
    until("the session to wait for the person", || {
        f.state(id) == Some(SessionState::WaitingForYou)
    })
    .await;
}

const ASKS: &str = "\
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit}
- hook: {event: PermissionRequest, tool_name: Bash, tool_input: {command: ls}}
- notify: \"Claude needs your permission\"
";

#[tokio::test]
async fn a_message_waits_for_a_slash_command_only_until_the_conversation_is_cleared() {
    let (f, id) = own(&answering(
        &format!(
            "{STARTED}- wait_line: /help
- wait_line: /clear
- hook: {{event: SessionStart, source: clear}}
"
        ),
        "all clear",
    ))
    .await;
    idle(&f, id).await;
    let ask = ask(id);

    typed(&f, id, "/help\r").await;
    f.shown(id, |seen| seen.contains("LINE=\"/help\"")).await;
    assert_eq!(
        tell(&f, &ask).await,
        Heard::Waiting(
            "A person sent the session a line it has not taken as a prompt, such as a slash command."
                .into()
        )
    );
    typed(&f, id, "/clear\r").await;

    assert_eq!(
        heard(&f, &ask, is_answered).await,
        Heard::Answered("all clear".into())
    );
}

#[tokio::test]
async fn an_answer_to_a_permission_prompt_does_not_hold_back_a_message() {
    let (f, id) = own(&answering(
        &format!("{ASKS}- wait_input\n- stop: {{last_assistant_message: \"listed\"}}\n"),
        "still here",
    ))
    .await;
    waits_for_the_person(&f, id).await;

    typed(&f, id, "1").await;
    typed(&f, id, "\r").await;
    idle(&f, id).await;

    assert_eq!(
        heard(&f, &ask(id), is_answered).await,
        Heard::Answered("still here".into())
    );
}

#[tokio::test]
async fn a_key_typed_after_a_permission_prompt_closed_holds_back_a_message() {
    let (f, id) = own(&answering(
        &format!("{ASKS}- sleep_ms: 1000\n- stop: {{last_assistant_message: \"listed\"}}\n"),
        "unasked",
    ))
    .await;
    waits_for_the_person(&f, id).await;
    idle(&f, id).await;

    typed(&f, id, "a").await;

    assert_eq!(
        tell(&f, &ask(id)).await,
        Heard::Waiting("A person has typed into the session and not sent it yet.".into())
    );
}

#[tokio::test]
async fn a_key_typed_after_a_permission_prompt_was_not_recorded_holds_back_a_message() {
    let (f, id) = own(&answering(STARTED, "unasked")).await;
    idle(&f, id).await;
    let live = f.sessions.inner.live(id).unwrap();
    f.store.lock().unwrap().fail(Op::Apply("session"), 1);

    let asked = Event::Hook(Hook::CodexPermissionRequest);
    f.sessions.inner.event(&live, asked).await.unwrap_err();
    typed(&f, id, "a").await;

    assert_eq!(f.state(id), Some(SessionState::Idle));
    assert_eq!(
        tell(&f, &ask(id)).await,
        Heard::Waiting("A person has typed into the session and not sent it yet.".into())
    );
}

#[tokio::test]
async fn lines_an_agent_took_as_one_prompt_do_not_lengthen_a_later_slash_commands_wait() {
    let (f, id) = own(&answering(
        &format!(
            "{STARTED}- wait_line: one
- wait_line: two
- hook: {{event: UserPromptSubmit}}
- stop: {{last_assistant_message: both}}
- print: \"both taken\"
- wait_line: /model
- wait_line: three
- hook: {{event: UserPromptSubmit}}
- stop: {{last_assistant_message: third}}
"
        ),
        "all settled",
    ))
    .await;
    idle(&f, id).await;
    let ask = ask(id);

    typed(&f, id, "one\r").await;
    typed(&f, id, "two\r").await;
    f.shown(id, |seen| seen.contains("both taken")).await;
    idle(&f, id).await;
    let terminal = f.terminal_of(id);
    let deadline = Instant::now() + WAIT;
    while f.terminals.claim(terminal).await.unwrap().is_none() {
        assert!(
            Instant::now() < deadline,
            "the second line is never dropped"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    typed(&f, id, "/model\r").await;
    f.shown(id, |seen| seen.contains("LINE=\"/model\"")).await;
    assert!(matches!(tell(&f, &ask).await, Heard::Waiting(_)));
    typed(&f, id, "three\r").await;

    assert_eq!(
        heard(&f, &ask, is_answered).await,
        Heard::Answered("all settled".into())
    );
}

const STILL_QUEUED: &str = "A line sent to the session may still be waiting for its turn.";

#[tokio::test]
async fn a_queued_line_holds_back_a_message_through_a_turn_it_did_not_begin() {
    let (f, id) = own(&answering(
        &format!(
            "{STARTED}- wait_line: one
- wait_line: two
- hook: {{event: UserPromptSubmit}}
- stop: {{last_assistant_message: first}}
- hook: {{event: UserPromptSubmit, prompt: \"<task-notification>\"}}
- print: \"notice began\"
- wait_line: go
- stop: {{last_assistant_message: noticed}}
- hook: {{event: UserPromptSubmit}}
- print: \"second began\"
- wait_line: go
- stop: {{last_assistant_message: second}}
"
        ),
        "its own answer",
    ))
    .await;
    idle(&f, id).await;
    let ask = ask(id);

    typed(&f, id, "one\r").await;
    typed(&f, id, "two\r").await;
    f.shown(id, |seen| seen.contains("notice began")).await;
    tokio::time::sleep(Duration::from_millis(600)).await;

    assert_eq!(f.state(id), Some(SessionState::Working));
    let claim = f.terminals.claim(f.terminal_of(id)).await.unwrap();
    assert!(claim.is_none(), "the queued line was dropped mid-turn");
    f.type_keys(id, b"go\n".to_vec()).await;
    f.shown(id, |seen| seen.contains("second began")).await;
    assert_eq!(
        tell(&f, &ask).await,
        Heard::Waiting("The session is working.".into())
    );
    f.type_keys(id, b"go\n".to_vec()).await;

    assert_eq!(
        heard(&f, &ask, is_answered).await,
        Heard::Answered("its own answer".into())
    );
}

#[tokio::test]
async fn a_line_taken_into_a_resumed_conversation_stops_holding_back_a_message() {
    let (f, id) = own(&answering(
        &format!(
            "{STARTED}- wait_line: /resume
- wait_line: old work
- hook: {{event: SessionStart, source: resume}}
"
        ),
        "resumed",
    ))
    .await;
    idle(&f, id).await;

    typed(&f, id, "/resume\r").await;
    typed(&f, id, "old work\r").await;

    assert_eq!(
        heard(&f, &ask(id), is_answered).await,
        Heard::Answered("resumed".into())
    );
}

#[tokio::test]
async fn a_message_behind_a_queued_line_says_what_it_waits_for() {
    let (f, id) = own(&answering(
        &format!(
            "{STARTED}- wait_line: one
- wait_line: two
- hook: {{event: UserPromptSubmit}}
- print: \"one taken\"
- wait_line: go
- stop: {{last_assistant_message: first}}
"
        ),
        "after the queue",
    ))
    .await;
    idle(&f, id).await;
    let ask = ask(id);

    typed(&f, id, "one\r").await;
    typed(&f, id, "two\r").await;
    f.shown(id, |seen| seen.contains("one taken")).await;
    let working = Heard::Waiting("The session is working.".into());
    assert_eq!(tell(&f, &ask).await, working);
    f.type_keys(id, b"go\n".to_vec()).await;

    let next = heard(&f, &ask, |heard| *heard != working).await;
    assert_eq!(next, Heard::Waiting(STILL_QUEUED.into()));
    assert_eq!(
        heard(&f, &ask, is_answered).await,
        Heard::Answered("after the queue".into())
    );
}

#[tokio::test]
async fn a_message_dropped_from_a_session_with_nothing_queued_blames_no_line() {
    let (f, id) = own(&answering(STARTED, "unasked")).await;
    idle(&f, id).await;
    let late = Tell {
        send: false,
        ..ask(id)
    };

    assert_eq!(tell(&f, &late).await, Heard::Waiting(String::new()));
    assert_eq!(tell(&f, &late).await, Heard::Dropped);
}
