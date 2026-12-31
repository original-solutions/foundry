use super::*;
use foundry_proto::factory::Provider;

fn bodies(provider: Provider) -> [Value; 2] {
    let id = uuid::Uuid::from_u128(0x56);
    let start = FactoryStart {
        builder: String::new(),
        project: foundry_proto::ids::ProjectId(id),
        login: "bot".into(),
        model: "gpt-5.5-codex".into(),
        effort: "high".into(),
        run: None,
        suite_elsewhere: false,
        provider,
    };
    let first = Message {
        line: "/factory-build o/r#5".into(),
        body: None,
    };
    [
        start_request(WorkspaceId(id), &start, &first),
        resume_request(SessionId(id), &start, &first, None),
    ]
    .map(|request| request.body.unwrap())
}

#[test]
fn a_start_and_a_resume_on_codex_name_it_with_the_runs_model_and_effort() {
    for body in bodies(Provider::Codex) {
        assert_eq!(body["provider"], "codex", "{body}");
        assert_eq!(body["model"], "gpt-5.5-codex", "{body}");
        assert_eq!(body["effort"], "high", "{body}");
    }
}

#[test]
fn a_start_and_a_resume_on_claude_say_nothing_of_an_agent() {
    for body in bodies(Provider::Claude) {
        assert!(body.get("provider").is_none(), "{body}");
    }
}
