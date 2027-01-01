use super::*;

#[tokio::test]
async fn a_shell_a_person_opens_waits_as_a_persons() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "shell").await;
    let before = crate::wall::system_ms();
    let reply = daemon
        .call("POST", &format!("/api/workspaces/{workspace}/shells"), None)
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let shell: TerminalId = reply.id();
    let mut text = String::new();
    daemon
        .terminals
        .input(
            shell,
            b"echo \"<$FOUNDRY_PLACE $FOUNDRY_PLACE_SINCE $FOUNDRY_PROJECT>\"\n"[..].into(),
        )
        .await
        .unwrap();
    for _ in 0..200 {
        let (snapshot, _) = daemon.terminals.attach(shell).await.unwrap();
        text = String::from_utf8_lossy(&snapshot.bytes).into_owned();
        if text.contains("<person ") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let said = text
        .split_once("<person ")
        .unwrap_or_else(|| panic!("the shell did not say a person's place: {text}"))
        .1;
    let (since, rest) = said.split_once(' ').unwrap();
    assert!(since.parse::<u64>().unwrap() >= before, "{text}");
    assert!(rest.starts_with(&format!("{project}>")), "{text}");
}
