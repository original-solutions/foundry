use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use foundry_proto::factory::OpenMessage;
use foundry_proto::state::SessionState::{Finished, Idle, Starting, WaitingForYou, Working};
use serde_json::{Value, json};

use super::*;
use crate::factory::vims::relay::hook;
use crate::factory::vims::relay::scripts::JOURNAL;
use crate::sessions::state::{Event, Hook, next_state};

const DONE: &str = "built it\nFACTORY-DONE: https://github.com/acme/widgets/pull/12";

fn start() -> Position {
    Position {
        offset: 0,
        state: Starting,
        prompts: 0,
        open: None,
    }
}

fn line(value: Value) -> String {
    format!("{value}\n")
}

fn session_start() -> String {
    line(
        json!({"hook_event_name": "SessionStart", "session_id": "1ccbc607-6ff8-4e68-87ab-ff2ce6d77a38"}),
    )
}

fn prompt(marker: u32) -> String {
    line(json!({"hook_event_name": "UserPromptSubmit", "marker": marker}))
}

fn toms_prompt() -> String {
    line(json!({"hook_event_name": "UserPromptSubmit"}))
}

fn notification_prompt() -> String {
    line(json!({"hook_event_name": "UserPromptSubmit", "task_notification": true}))
}

fn tool() -> String {
    line(json!({"hook_event_name": "PreToolUse"}))
}

fn stop(message: &str) -> String {
    stop_with(message, json!([]))
}

fn stop_with(message: &str, tasks: Value) -> String {
    line(json!({
        "hook_event_name": "Stop",
        "last_assistant_message": message,
        "background_tasks": tasks,
    }))
}

fn agent_at_work() -> Value {
    json!([{"type": "subagent", "status": "running"}])
}

fn shell_at_work() -> Value {
    json!([{"type": "shell", "status": "running"}])
}

fn joined(lines: &[String]) -> String {
    lines.concat()
}

fn result(n: u64, message: &str) -> MessageResult {
    MessageResult {
        n,
        message: message.to_owned(),
        error: None,
    }
}

fn failed_result(n: u64, message: &str, error: &str) -> MessageResult {
    MessageResult {
        n,
        message: message.to_owned(),
        error: Some(error.to_owned()),
    }
}

fn open(n: u64, ended: bool) -> Option<OpenMessage> {
    Some(OpenMessage { n, ended })
}

mod whole_lines_and_offsets {
    use super::*;

    #[test]
    fn every_whole_line_is_applied_and_the_offset_moves_past_them() {
        let journal = joined(&[session_start(), prompt(1), tool()]);
        let read = read(start(), &journal);
        assert_eq!(
            read.position,
            Position {
                offset: journal.len() as u64,
                state: Working,
                prompts: 1,
                open: open(1, false),
            }
        );
        assert!(read.results.is_empty());
    }

    #[test]
    fn a_half_written_last_line_is_left_for_the_next_read() {
        let whole = joined(&[session_start(), prompt(1)]);
        let half = stop("done");
        let (written, rest) = half.split_at(10);
        let first = read(start(), &format!("{whole}{written}"));
        assert_eq!(first.position.offset, whole.len() as u64);
        assert_eq!(first.position.state, Working);
        assert!(first.results.is_empty());

        let second = read(first.position, &format!("{written}{rest}"));
        assert_eq!(second.position.offset, (whole.len() + half.len()) as u64);
        assert_eq!(second.position.state, Idle);
        assert_eq!(second.results, vec![result(1, "done")]);
    }

    #[test]
    fn a_read_with_no_whole_line_changes_nothing() {
        let from = Position {
            offset: 4096,
            state: Working,
            prompts: 3,
            open: open(2, false),
        };
        for journal in ["", "{\"hook_event_name\":\"St"] {
            let read = read(from, journal);
            assert_eq!(read.position, from, "{journal:?}");
            assert!(read.results.is_empty());
        }
    }

    #[test]
    fn an_offset_counts_from_where_the_read_began() {
        let from = Position {
            offset: 4096,
            ..start()
        };
        let journal = session_start();
        assert_eq!(
            read(from, &journal).position.offset,
            4096 + journal.len() as u64
        );
    }

    #[test]
    fn a_line_that_is_not_a_hook_is_passed_over_and_its_bytes_counted() {
        let journal = joined(&[
            session_start(),
            "{\"hook_event_name\":\"Sto\n".to_owned(),
            "\n".to_owned(),
            "not json\n".to_owned(),
            line(json!({"marker": 3})),
            line(json!([1, 2])),
            prompt(1),
        ]);
        let read = read(start(), &journal);
        assert_eq!(read.position.offset, journal.len() as u64);
        assert_eq!(read.position.prompts, 1);
        assert_eq!(read.position.state, Working);
        assert_eq!(read.position.open, open(1, false));
    }

    #[test]
    fn a_new_owner_carries_on_from_the_stored_offset_with_nothing_applied_twice() {
        let before = joined(&[session_start(), prompt(1), stop("first")]);
        let after = joined(&[prompt(2), stop("second")]);
        let journal = format!("{before}{after}");

        let old_owner = read(start(), &before);
        assert_eq!(old_owner.results, vec![result(1, "first")]);

        let stored = old_owner.position;
        let new_owner = read(stored, &journal[stored.offset as usize..]);
        assert_eq!(new_owner.results, vec![result(2, "second")]);
        assert_eq!(
            new_owner.position,
            Position {
                offset: journal.len() as u64,
                state: Idle,
                prompts: 2,
                open: open(2, true),
            }
        );
        assert_eq!(new_owner.position, read(start(), &journal).position);
    }

    #[test]
    fn reading_a_journal_in_any_pieces_ends_where_reading_it_whole_does() {
        let journal = joined(&[
            session_start(),
            prompt(1),
            tool(),
            stop_with("waiting on the agent", agent_at_work()),
            notification_prompt(),
            stop(DONE),
            toms_prompt(),
            stop("tom's answer"),
        ]);
        let whole = read(start(), &journal);
        for cut in 0..=journal.len() {
            let first = read(start(), &journal[..cut]);
            let rest = read(first.position, &journal[first.position.offset as usize..]);
            assert_eq!(rest.position, whole.position, "cut at {cut}");
            let results: Vec<_> = first.results.into_iter().chain(rest.results).collect();
            assert_eq!(results, whole.results, "cut at {cut}");
        }
    }
}

mod state_and_counts {
    use super::*;

    #[test]
    fn the_state_follows_each_hook_as_a_session_on_a_machine_does() {
        let lines = [
            session_start(),
            prompt(1),
            tool(),
            line(json!({"hook_event_name": "Notification", "message": "Which branch?"})),
            line(json!({"hook_event_name": "PostToolUse"})),
            stop_with("still at work", agent_at_work()),
            line(
                json!({"hook_event_name": "Notification", "notification_type": "idle_prompt", "message": "Claude is waiting for your input"}),
            ),
            stop("done"),
            line(json!({"hook_event_name": "SessionEnd", "reason": "clear"})),
            line(json!({"hook_event_name": "SessionEnd", "reason": "prompt_input_exit"})),
        ];
        let mut position = start();
        let mut want = Starting;
        for one in &lines {
            let payload: Value = serde_json::from_str(one).unwrap();
            want = next_state(want, Event::Hook(Hook::from_payload(&payload).unwrap()));
            position = read(position, one).position;
            assert_eq!(position.state, want, "{one}");
        }
        assert_eq!(want, Finished);
    }

    #[test]
    fn a_failed_tool_counts_as_one_that_ran_unless_the_turn_ended() {
        let failed = || line(json!({"hook_event_name": "PostToolUseFailure"}));
        let asked = line(
            json!({"hook_event_name": "Notification", "notification_type": "permission_prompt", "message": "Claude needs your permission to use Bash"}),
        );
        let running = joined(&[session_start(), prompt(1), tool(), asked, failed()]);
        assert_eq!(read(start(), &running).position.state, Working);
        let ended = joined(&[session_start(), prompt(1), tool(), stop("done"), failed()]);
        assert_eq!(read(start(), &ended).position.state, Idle);
    }

    #[test]
    fn a_question_makes_a_working_session_wait() {
        let journal = joined(&[
            session_start(),
            prompt(1),
            line(
                json!({"hook_event_name": "Notification", "notification_type": "permission_prompt", "message": "Claude needs your permission to use Bash"}),
            ),
        ]);
        assert_eq!(read(start(), &journal).position.state, WaitingForYou);
    }

    #[test]
    fn every_prompt_counts_a_task_notification_and_one_of_toms_included() {
        let journal = joined(&[
            session_start(),
            prompt(1),
            stop_with("still at work", agent_at_work()),
            notification_prompt(),
            stop("done"),
            toms_prompt(),
            stop("hi"),
            notification_prompt(),
        ]);
        assert_eq!(read(start(), &journal).position.prompts, 4);
    }

    #[test]
    fn the_count_carries_on_from_the_one_stored() {
        let from = Position {
            offset: 100,
            state: Idle,
            prompts: 7,
            open: open(3, true),
        };
        let read = read(from, &joined(&[prompt(4), toms_prompt()]));
        assert_eq!(read.position.prompts, 9);
    }
}

mod message_results {
    use super::*;

    #[test]
    fn a_prompt_with_marker_n_opens_message_n_and_the_stop_after_it_is_its_result() {
        let opened = read(start(), &joined(&[session_start(), prompt(5)]));
        assert_eq!(opened.position.open, open(5, false));
        assert!(opened.results.is_empty());

        let ended = read(opened.position, &stop(DONE));
        assert_eq!(ended.results, vec![result(5, DONE)]);
        assert_eq!(ended.position.open, open(5, true));
        assert_eq!(ended.position.state, Idle);
    }

    #[test]
    fn the_reminder_carries_its_marker_and_its_stop_is_message_ns_result() {
        let journal = joined(&[
            session_start(),
            prompt(3),
            stop("no result line"),
            prompt(4),
            stop("FACTORY-STOP: stuck"),
        ]);
        let read = read(start(), &journal);
        assert_eq!(
            read.results,
            vec![
                result(3, "no result line"),
                result(4, "FACTORY-STOP: stuck")
            ]
        );
        assert_eq!(read.position.open, open(4, true));
    }

    #[test]
    fn a_stop_with_a_background_agent_at_work_is_no_result_unless_its_last_line_is_one() {
        let at_work = read(
            start(),
            &joined(&[
                session_start(),
                prompt(2),
                stop_with("the agent is still running", agent_at_work()),
            ]),
        );
        assert!(at_work.results.is_empty());
        assert_eq!(at_work.position.open, open(2, false));
        assert_eq!(at_work.position.state, Working);

        let last_word = read(at_work.position, &stop_with(DONE, agent_at_work()));
        assert_eq!(last_word.results, vec![result(2, DONE)]);
        assert_eq!(last_word.position.open, open(2, true));
    }

    #[test]
    fn a_stop_with_only_a_background_shell_at_work_is_the_result() {
        let read = read(
            start(),
            &joined(&[
                session_start(),
                prompt(2),
                stop_with("started the server", shell_at_work()),
            ]),
        );
        assert_eq!(read.results, vec![result(2, "started the server")]);
        assert_eq!(read.position.open, open(2, true));
        assert_eq!(read.position.state, Idle);
    }

    #[test]
    fn a_failed_stop_ends_message_ns_turn() {
        let journal = joined(&[
            session_start(),
            prompt(6),
            line(json!({"hook_event_name": "StopFailure", "background_tasks": []})),
        ]);
        let read = read(start(), &journal);
        assert_eq!(read.results, vec![failed_result(6, "", "unknown")]);
        assert_eq!(read.position.open, open(6, true));
        assert_eq!(read.position.state, Idle);
    }

    #[test]
    fn a_prompt_with_no_marker_is_toms_and_its_stop_is_no_result() {
        let journal = joined(&[session_start(), toms_prompt(), stop(DONE)]);
        let read = read(start(), &journal);
        assert!(read.results.is_empty());
        assert_eq!(read.position.open, None);
        assert_eq!(read.position.prompts, 1);
        assert_eq!(read.position.state, Idle);
    }

    #[test]
    fn a_later_message_before_ns_stop_leaves_n_with_no_result_and_the_stop_is_the_later_ones() {
        for before_it in [tool(), stop_with("waiting on the agent", agent_at_work())] {
            let journal = joined(&[
                session_start(),
                prompt(3),
                before_it.clone(),
                prompt(4),
                stop(DONE),
            ]);
            let read = read(start(), &journal);
            assert_eq!(read.results, vec![result(4, DONE)], "{before_it}");
            assert_eq!(read.position.open, open(4, true), "{before_it}");
            assert_eq!(read.position.prompts, 2, "{before_it}");
        }
    }

    #[test]
    fn toms_prompt_before_message_ns_stop_leaves_n_with_no_result_and_his_stop_is_none() {
        let journal = joined(&[session_start(), prompt(7), tool(), toms_prompt()]);
        let cut_short = read(start(), &journal);
        assert!(cut_short.results.is_empty());
        assert_eq!(cut_short.position.open, open(7, true));

        let his_stop = read(cut_short.position, &stop(DONE));
        assert!(his_stop.results.is_empty());
        assert_eq!(his_stop.position.open, open(7, true));
        assert_eq!(his_stop.position.state, Idle);
    }

    #[test]
    fn toms_prompt_after_message_ns_result_takes_nothing_from_it() {
        let journal = joined(&[
            session_start(),
            prompt(7),
            stop(DONE),
            toms_prompt(),
            stop("FACTORY-STOP: stuck"),
        ]);
        let read = read(start(), &journal);
        assert_eq!(read.results, vec![result(7, DONE)]);
        assert_eq!(read.position.open, open(7, true));
    }

    #[test]
    fn a_marked_prompt_opens_its_message_whatever_the_open_one() {
        let ended = Position {
            offset: 2048,
            state: Idle,
            prompts: 5,
            open: open(7, true),
        };
        let again = read(ended, &joined(&[prompt(7), stop("again")]));
        assert_eq!(again.results, vec![result(7, "again")]);
        assert_eq!(again.position.open, open(7, true));

        let working = Position {
            state: Working,
            open: open(7, false),
            ..ended
        };
        let older = read(working, &joined(&[prompt(5), stop(DONE)]));
        assert_eq!(older.results, vec![result(5, DONE)]);
        assert_eq!(older.position.open, open(5, true));
        assert_eq!(older.position.prompts, 6);
    }

    #[test]
    fn a_new_owner_between_message_ns_prompt_and_its_stop_reads_the_stop_as_ns_result() {
        let stored = Position {
            offset: 2048,
            state: Working,
            prompts: 5,
            open: open(5, false),
        };
        let read = read(stored, &joined(&[tool(), stop(DONE)]));
        assert_eq!(read.results, vec![result(5, DONE)]);
        assert_eq!(read.position.open, open(5, true));
        assert_eq!(read.position.prompts, 5);
    }

    #[test]
    fn a_new_owner_after_message_ns_result_reads_no_second_one() {
        let stored = Position {
            offset: 2048,
            state: Idle,
            prompts: 5,
            open: open(5, true),
        };
        let read = read(stored, &joined(&[notification_prompt(), stop(DONE)]));
        assert!(read.results.is_empty());
        assert_eq!(read.position.open, open(5, true));
    }
}

mod stop_failure {
    use super::*;

    const REJECTED: &str = "API Error: Request rejected (429) · Rate limited";

    fn stop_failure(message: &str, error: Option<&str>, tasks: Value) -> String {
        let mut event = json!({
            "hook_event_name": "StopFailure",
            "last_assistant_message": message,
            "background_tasks": tasks,
        });
        if let Some(error) = error {
            event["error"] = json!(error);
        }
        line(event)
    }

    #[test]
    fn message_ns_failed_stop_reads_as_ns_result_with_its_text_and_error() {
        let journal = joined(&[
            session_start(),
            prompt(6),
            stop_failure(REJECTED, Some("rate_limit"), json!([])),
        ]);
        let read = read(start(), &journal);
        assert_eq!(read.results, vec![failed_result(6, REJECTED, "rate_limit")]);
        assert_eq!(read.position.open, open(6, true));
        assert_eq!(read.position.state, Idle);
    }

    #[test]
    fn a_failed_stop_with_no_error_reads_as_an_unknown_error() {
        let journal = joined(&[
            session_start(),
            prompt(6),
            stop_failure(REJECTED, None, json!([])),
        ]);
        assert_eq!(
            read(start(), &journal).results,
            vec![failed_result(6, REJECTED, "unknown")]
        );
    }

    #[test]
    fn a_stop_s_result_has_no_error() {
        let journal = joined(&[session_start(), prompt(6), stop("")]);
        let read = read(start(), &journal);
        assert_eq!(read.results, vec![result(6, "")]);
        assert_eq!(read.results[0].error, None);
    }

    #[test]
    fn a_failed_stop_with_an_agent_at_work_is_no_result_and_the_stop_that_ends_the_turn_is() {
        let waiting = read(
            start(),
            &joined(&[
                session_start(),
                prompt(6),
                stop_failure(REJECTED, Some("rate_limit"), agent_at_work()),
            ]),
        );
        assert!(waiting.results.is_empty());
        assert_eq!(waiting.position.open, open(6, false));
        assert_eq!(waiting.position.state, Working);

        let ends = read(
            waiting.position,
            &joined(&[notification_prompt(), stop(DONE)]),
        );
        assert_eq!(ends.results, vec![result(6, DONE)]);
    }

    #[test]
    fn a_failed_stop_with_an_agent_at_work_that_ends_on_a_result_line_is_the_result() {
        let journal = joined(&[
            session_start(),
            prompt(6),
            stop_failure(DONE, Some("rate_limit"), agent_at_work()),
        ]);
        assert_eq!(
            read(start(), &journal).results,
            vec![failed_result(6, DONE, "rate_limit")]
        );
    }
}

mod task_notifications {
    use super::*;

    #[test]
    fn after_a_stop_with_an_agent_at_work_the_notification_goes_on_with_message_ns_turn() {
        let journal = joined(&[
            session_start(),
            prompt(4),
            stop_with("waiting on the agent", agent_at_work()),
        ]);
        let waiting = read(start(), &journal);
        assert!(waiting.results.is_empty());
        assert_eq!(waiting.position.prompts, 1);

        let goes_on = read(waiting.position, &notification_prompt());
        assert!(goes_on.results.is_empty());
        assert_eq!(goes_on.position.state, Working);
        assert_eq!(goes_on.position.prompts, 2);
        assert_eq!(goes_on.position.open, open(4, false));

        let ends = read(goes_on.position, &stop(DONE));
        assert_eq!(ends.results, vec![result(4, DONE)]);
        assert_eq!(ends.position.open, open(4, true));
    }

    #[test]
    fn after_a_stop_with_only_a_shell_at_work_the_notifications_stop_is_no_second_result() {
        let journal = joined(&[
            session_start(),
            prompt(4),
            stop_with("started it", shell_at_work()),
        ]);
        let ended = read(start(), &journal);
        assert_eq!(ended.results, vec![result(4, "started it")]);
        assert_eq!(ended.position.state, Idle);

        let notified = read(ended.position, &notification_prompt());
        assert_eq!(notified.position.state, Working);
        assert_eq!(notified.position.prompts, 2);
        assert_eq!(notified.position.open, open(4, true));

        let its_stop = read(notified.position, &stop(DONE));
        assert!(its_stop.results.is_empty());
        assert_eq!(its_stop.position.state, Idle);
        assert_eq!(its_stop.position.open, open(4, true));
    }

    #[test]
    fn a_notification_with_no_open_message_opens_none() {
        let journal = joined(&[
            session_start(),
            toms_prompt(),
            stop_with("waiting", agent_at_work()),
            notification_prompt(),
            stop(DONE),
        ]);
        let read = read(start(), &journal);
        assert!(read.results.is_empty());
        assert_eq!(read.position.open, None);
        assert_eq!(read.position.prompts, 2);
    }

    #[test]
    fn a_notification_line_that_names_a_marker_too_opens_nothing() {
        let journal = joined(&[
            session_start(),
            prompt(4),
            stop("done"),
            line(
                json!({"hook_event_name": "UserPromptSubmit", "marker": 5, "task_notification": true}),
            ),
            stop(DONE),
        ]);
        let read = read(start(), &journal);
        assert_eq!(read.results, vec![result(4, "done")]);
        assert_eq!(read.position.open, open(4, true));
    }
}

mod as_the_hook_writes_it {
    use super::*;

    struct Workspace {
        root: tempfile::TempDir,
    }

    impl Workspace {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            fs::create_dir(root.path().join("session")).unwrap();
            Self { root }
        }

        fn folder(&self) -> String {
            self.root
                .path()
                .join("session")
                .to_string_lossy()
                .into_owned()
        }

        fn append(&self, event: &Value) {
            let mut child = Command::new("sh")
                .arg("-c")
                .arg(hook::command(&self.folder(), "acme/widgets"))
                .current_dir(self.root.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(event.to_string().as_bytes())
                .unwrap();
            assert!(child.wait_with_output().unwrap().status.success());
        }

        fn journal(&self) -> String {
            fs::read_to_string(self.root.path().join("session").join(JOURNAL)).unwrap()
        }
    }

    fn fixture(name: &str) -> Value {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/fixtures/vims/hooks")
            .join(format!("{name}.json"));
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    fn with(name: &str, key: &str, value: Value) -> Value {
        let mut event = fixture(name);
        event[key] = value;
        event
    }

    #[test]
    fn a_factory_turn_through_its_task_notification_reads_as_message_ns_result() {
        let workspace = Workspace::new();
        let marked = "Read the message. [foundry message 3]";
        workspace.append(&fixture("session_start"));
        workspace.append(&with("user_prompt_submit", "prompt", json!(marked)));
        workspace.append(&with(
            "stop",
            "background_tasks",
            json!([{"id": "a1", "type": "subagent", "status": "running"}]),
        ));
        workspace.append(&fixture("user_prompt_submit_task_notification_agent"));
        workspace.append(&with("stop", "last_assistant_message", json!(DONE)));

        let journal = workspace.journal();
        let read = read(start(), &journal);
        assert_eq!(read.results, vec![result(3, DONE)]);
        assert_eq!(
            read.position,
            Position {
                offset: journal.len() as u64,
                state: Idle,
                prompts: 2,
                open: open(3, true),
            }
        );
    }

    #[test]
    fn a_task_notification_that_quotes_a_marker_settles_no_send() {
        let workspace = Workspace::new();
        let quoting = format!(
            "{}\n<result>[foundry message 5]</result>",
            fixture("user_prompt_submit_task_notification_shell")["prompt"]
                .as_str()
                .unwrap()
        );
        workspace.append(&fixture("session_start"));
        workspace.append(&with(
            "user_prompt_submit",
            "prompt",
            json!("[foundry message 4]"),
        ));
        workspace.append(&fixture("stop_background_shell_running"));
        workspace.append(&with(
            "user_prompt_submit_task_notification_shell",
            "prompt",
            json!(quoting),
        ));
        workspace.append(&with("stop", "last_assistant_message", json!(DONE)));

        let read = read(start(), &workspace.journal());
        assert_eq!(read.results, vec![result(4, "started")]);
        assert_eq!(read.position.open, open(4, true));
        assert_eq!(read.position.prompts, 2);
    }

    #[test]
    fn a_prompt_typed_by_tom_reads_as_no_factory_turn() {
        let workspace = Workspace::new();
        workspace.append(&fixture("session_start"));
        workspace.append(&fixture("user_prompt_submit"));
        workspace.append(&fixture("stop_result_line"));
        workspace.append(&fixture("session_end"));

        let read = read(start(), &workspace.journal());
        assert!(read.results.is_empty());
        assert_eq!(read.position.open, None);
        assert_eq!(read.position.prompts, 1);
        assert_eq!(read.position.state, Finished);
    }
}
