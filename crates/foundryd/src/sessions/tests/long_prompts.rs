use super::*;

const SCRIPT: &str = "- hook: {event: SessionStart}\n- wait_prompt\n- wait_input\n";

fn long_skill_prompt() -> String {
    let lines: Vec<String> = (0..40)
        .map(|n| format!("{n:02} then fix the login é {}", "x".repeat(30)))
        .collect();
    format!("/weekly-deps bump everything\n{}", lines.join("\n"))
}

fn sessions_dir(f: &Fixture) -> PathBuf {
    f.data.path().join("sessions")
}

fn body_file(f: &Fixture, id: SessionId) -> PathBuf {
    prompt_file(&std::fs::canonicalize(sessions_dir(f)).unwrap(), id)
}

fn rule_for(path: &Path) -> String {
    let path = path.to_str().unwrap();
    assert!(!path.contains(['?', ']', '\\']), "{path}");
    format!("Read(/{})", path.replace('[', r"\[").replace('*', r"\*"))
}

fn allowed(f: &Fixture, id: SessionId) -> Vec<String> {
    let settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap();
    settings["permissions"]["allow"]
        .as_array()
        .map(|rules| {
            rules
                .iter()
                .map(|rule| rule.as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

fn files_left(f: &Fixture) -> usize {
    std::fs::read_dir(sessions_dir(f))
        .map(|dir| dir.flatten().count())
        .unwrap_or(0)
}

async fn typed_line(f: &Fixture, id: SessionId) -> String {
    let shown = Shown::until(f, id, |s| s.prompts().len() == 1).await;
    shown.prompts().remove(0)
}

#[tokio::test]
async fn a_long_skill_prompt_is_typed_as_one_line_naming_a_private_file_that_holds_it() {
    let f = Fixture::with_prefix(SCRIPT, "fl[*").await;
    let real = f.data.path().join("real-sessions");
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, sessions_dir(&f)).unwrap();
    let real = std::fs::canonicalize(&real).unwrap();
    let prompt = long_skill_prompt();

    let id = start_on(&f, &prompt).await;

    let body = body_file(&f, id);
    assert!(body.starts_with(&real), "{}", body.display());
    assert_eq!(std::fs::read_to_string(&body).unwrap(), prompt);
    assert_eq!(
        std::fs::metadata(&body).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let line = typed_line(&f, id).await;
    assert_eq!(
        line,
        format!(
            "/weekly-deps bump everything{}{}",
            claude::READ_FIRST,
            body.display()
        )
    );
    let rule = rule_for(&body);
    assert!(rule.contains(r"\[\*"), "{rule}");
    let allowed = allowed(&f, id);
    assert_eq!(
        allowed.iter().filter(|r| **r == rule).count(),
        1,
        "{allowed:?}"
    );
    assert!(
        !allowed.iter().any(|r| *r != rule && r.contains(PROMPT)),
        "{allowed:?}"
    );
}

#[tokio::test]
async fn with_no_sessions_dir_the_start_still_writes_the_body_file_and_the_rule() {
    let f = Fixture::new(SCRIPT).await;
    assert!(!sessions_dir(&f).exists());

    let id = start_on(&f, &long_skill_prompt()).await;

    let body = body_file(&f, id);
    assert_eq!(std::fs::read_to_string(&body).unwrap(), long_skill_prompt());
    assert!(allowed(&f, id).contains(&rule_for(&body)));
    assert!(
        typed_line(&f, id)
            .await
            .ends_with(&body.display().to_string())
    );
}

#[tokio::test]
async fn a_short_prompt_writes_no_body_file_and_no_rule_for_one() {
    let f = Fixture::new(SCRIPT).await;

    let id = start_on(&f, "/weekly-deps bump everything").await;

    assert_eq!(typed_line(&f, id).await, "/weekly-deps bump everything");
    assert!(!body_file(&f, id).exists());
    assert!(
        !allowed(&f, id).iter().any(|r| r.contains(PROMPT)),
        "{:?}",
        allowed(&f, id)
    );
}

#[tokio::test]
async fn a_command_too_long_to_fit_fails_the_start_and_writes_no_file() {
    let f = Fixture::new(SCRIPT).await;
    let prompt = format!("/{}\nmore", "n".repeat(480));

    let error = f
        .sessions
        .start_with(
            WorkspaceId::random(),
            f.worktree.path(),
            MODEL,
            Some(&prompt),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, SessionError::PromptLine), "{error:?}");
    assert_eq!(files_left(&f), 0, "a file is left");
    assert_eq!(session_records(&f.store, f.me), 0);
}

#[tokio::test]
async fn the_body_file_is_gone_after_the_child_exits() {
    let f = Fixture::new(SCRIPT).await;
    let id = start_on(&f, &long_skill_prompt()).await;
    let body = body_file(&f, id);
    typed_line(&f, id).await;
    assert!(body.exists());

    f.enter(id).await;
    until("the exit to be seen", || f.files_gone(id)).await;

    assert!(!body.exists());
}

#[tokio::test]
async fn the_body_file_is_gone_after_a_failed_start() {
    let f = Fixture::new(SCRIPT).await;
    fail_next_writes(&f, 1);

    let error = f
        .sessions
        .start_with(
            WorkspaceId::random(),
            f.worktree.path(),
            MODEL,
            Some(&long_skill_prompt()),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, SessionError::Store(_)), "{error:?}");
    assert_eq!(files_left(&f), 0, "a file is left");
}
