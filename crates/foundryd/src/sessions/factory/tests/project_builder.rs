use super::*;

const SCRIPT: &str = "- wait_input\n";

fn line() -> Message {
    Message {
        line: "/acme-build o/r#5 {body}".into(),
        body: Some("The brief.".into()),
    }
}

async fn begun(f: &Fx) -> Result<SessionId, String> {
    f.sessions
        .start_factory(
            WorkspaceId::random(),
            f.worktree.path(),
            FactoryStart {
                builder: "acme-build".into(),
                ..f.start_for(ProjectId::random())
            },
            line(),
        )
        .await
        .map_err(|error| error.to_string())
}

fn hold(f: &Fx, skill: &str) {
    let folder = f.git_home.path().join(".claude/skills").join(skill);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("SKILL.md"),
        format!("---\nname: {skill}\ndescription: Builds.\n---\n"),
    )
    .unwrap();
}

#[tokio::test]
async fn a_build_whose_hub_lacks_the_projects_skill_starts_nothing_and_names_it() {
    let f = Fx::new(SCRIPT).await;
    assert_eq!(
        begun(&f).await,
        Err(
            "this machine's skills hub has no acme-build, which this project's Build workflow names"
                .to_owned()
        )
    );
}

#[tokio::test]
async fn a_build_with_the_projects_skill_starts_on_a_machine_that_lost_factory_build() {
    let f = Fx::new(SCRIPT).await;
    std::fs::remove_dir_all(f.git_home.path().join(".claude/skills/factory-build")).unwrap();
    hold(&f, "acme-build");
    begun(&f).await.unwrap();
}
