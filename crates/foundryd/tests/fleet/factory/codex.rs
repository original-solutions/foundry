use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use foundry_proto::factory::{
    AccountKind, AccountRecord, AccountStatus, AgentCan, AgentHeld, AgentHeldModel, AgentModel,
    FactoryBody, IdentityKey, Plan, Provider,
};
use foundry_proto::ids::{AccountId, MachineId};
use foundry_proto::record::{Record, Session};
use foundryd::secrets::Secrets as _;
use foundryd::store::Store;

use super::build::{gone, named};
use super::{Harness, Held, INSTRUCTOR, Options, isolated, lock, shim};

const MODEL: &str = "gpt-5.5";
const EFFORT: &str = "high";
const LABEL: &str = "fleet";
const KEY: &str = "sk-fleet-made-up-codex-key";

const SHIM: &str = r#"agent_bin=$1; scripts=$2; marks=$3; shift 3
case " $* " in
  *" -p "*) ;;
  *) exec "$agent_bin" codex "$@" ;;
esac
given=; profile=; before=
for arg do
  if [ "$before" = -p ]; then profile=$arg; fi
  before=$arg
  given="$given '$(printf '%s' "$arg" | sed "s/'/'\\\\''/g")'"
done
messages=$PWD
words='s/.*The code is in \(.*\), not in the folder you start in\..*/\1/p'
cd -- "$(sed -n "$words" "$CODEX_HOME/$profile.config.toml" | head -n 1)" || exit 9
agent() {
  steps=$(mktemp "$scripts/steps.XXXXXX")
  printf '%s\n' "$1" > "$steps"
  eval "set -- $given"
  (cd -- "$messages" && exec "$agent_bin" codex --script "$steps" "$@")
}
"#;

pub fn command(agent: &Path, scripts: &Path, marks: &Path) -> Vec<String> {
    let mut command: Vec<String> = ["sh", "-c"].map(String::from).to_vec();
    command.push(shim(SHIM));
    command.push("sh".into());
    command.extend([agent, scripts, marks].map(|path| path.display().to_string()));
    command
}

pub fn held() -> AgentHeld {
    AgentHeld {
        provider: Provider::Codex,
        version: Some("0.179.0".into()),
        models: vec![AgentHeldModel {
            model: MODEL.into(),
            efforts: vec![EFFORT.into()],
        }],
        seat: AgentCan::default(),
        build: AgentCan {
            can: true,
            why: None,
            account_only: false,
        },
        signed_in: None,
        accounts: false,
    }
}

fn identity() -> IdentityKey {
    IdentityKey::new("key", LABEL)
}

pub fn sign_in(me: MachineId, store: &Mutex<Store>, secrets: &Held, home: &Path) {
    let id = AccountId::random();
    secrets.set(&format!("provider-key:{id}"), KEY).unwrap();
    let directory = home.join("accounts").join(LABEL);
    std::fs::create_dir_all(&directory).unwrap();
    let skill =
        PathBuf::from(std::env::var_os("HOME").unwrap()).join(".claude/skills/factory-build");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: factory-build\ndescription: d\n---\n",
    )
    .unwrap();
    lock(store)
        .write_own_factory(
            me,
            FactoryBody::Account(AccountRecord {
                kind: AccountKind::ApiKey,
                id,
                owner: me,
                provider: Provider::Codex,
                identity: identity(),
                email: LABEL.into(),
                plan: Plan::default(),
                directory: directory.display().to_string(),
                default_login: false,
                status: AccountStatus::Ready,
                at_limit: None,
                removed: false,
            }),
        )
        .unwrap();
}

fn takes_its_prompt_and_reports(pr: u64) -> String {
    format!(
        r#"agent '- hook: {{event: SessionStart}}
- first_prompt
- stop: {{last_assistant_message: "Opened the pull request.\nFACTORY-DONE: https://github.com/acme/widgets/pull/{pr}"}}
- wait_input'
"#
    )
}

fn only_session(h: &Harness, workspace: &str) -> Record<Session> {
    let made = h.workspaces_named(workspace);
    assert_eq!(made.len(), 1, "{workspace}");
    let sessions = h.sessions_in(made[0].body.id);
    assert_eq!(sessions.len(), 1, "{workspace}");
    sessions.into_iter().next().unwrap()
}

async fn puts_builds_on_codex() -> Harness {
    let h = Harness::start(Options {
        builders: vec![1],
        codex: true,
        ..Options::default()
    })
    .await;
    h.edit_settings(|settings| {
        let order = &mut settings
            .accounts
            .providers
            .entry(Provider::Codex)
            .or_default()
            .order;
        if !order.contains(&identity()) {
            order.push(identity());
        }
        if let Some(factory) = &mut settings.factory {
            factory.codex = Some(AgentModel {
                model: MODEL.into(),
                effort: EFFORT.into(),
            });
        }
    })
    .await;
    h
}

fn on_codex_on_the_worker(h: &Harness, name: &str, session: &Record<Session>) {
    assert_eq!(session.owner, h.fleet.daemons[1].id, "{name}");
    assert_eq!(session.body.provider, Provider::Codex, "{name}");
    assert_eq!(session.body.model, MODEL, "{name}");
    assert_eq!(
        session.body.account.as_ref().map(|held| &held.identity),
        Some(&identity()),
        "{name}"
    );
}

#[test]
fn a_run_starts_on_codex_takes_a_feedback_round_and_resumes_on_codex() {
    isolated(
        module_path!(),
        "a_run_starts_on_codex_takes_a_feedback_round_and_resumes_on_codex",
        || async {
            let h = puts_builds_on_codex().await;
            h.github.pull(101, "fac/12-1", 12);
            h.script(
                12,
                &format!(
                    "commit feature.txt 'the feature' 'add the feature'\ngit push -q origin HEAD\n{}",
                    takes_its_prompt_and_reports(101)
                ),
            );
            h.ready(12, "Make the widgets faster");
            h.reaches(12, "factory:pr-open").await;
            gone(&h, "fac/12-1").await;

            h.script(
                12,
                "agent '- hook: {event: SessionStart}\n- first_prompt'\nexit 3\n",
            );
            h.script(
                12,
                &format!(
                    "commit blue.txt 'blue' 'make them blue'\ngit push -q origin HEAD\n{}",
                    takes_its_prompt_and_reports(101)
                ),
            );
            tokio::time::sleep(Duration::from_millis(1100)).await;
            h.github
                .comment_as(101, INSTRUCTOR, "Please also make them blue.");
            h.made("fac/12-1-f1").await;
            let resumed = h.made("fac/12-1-r1").await;
            h.reaches(12, "factory:pr-open").await;

            assert_eq!(resumed.owner, h.fleet.daemons[1].id);
            assert_eq!(named(&h, 12, "session_interrupted").len(), 1);
            let names = ["fac/12-1", "fac/12-1-f1", "fac/12-1-r1"];
            let sessions = names.map(|name| only_session(&h, name));
            for (name, session) in names.iter().zip(&sessions) {
                on_codex_on_the_worker(&h, name, session);
            }
            h.no_unknown_calls();
        },
    );
}

#[test]
fn a_stuck_codex_build_is_resumed_on_codex_with_its_own_conversation() {
    isolated(
        module_path!(),
        "a_stuck_codex_build_is_resumed_on_codex_with_its_own_conversation",
        || async {
            let h = puts_builds_on_codex().await;
            h.github.pull(101, "fac/12-1", 12);
            h.script(
                12,
                r#"commit feature.txt 'the feature' 'add the feature'
git push -q origin HEAD
agent '- hook: {event: SessionStart}
- first_prompt
- stop: {last_assistant_message: "I need a hand.\nFACTORY-STOP: stuck"}
- wait_input'
"#,
            );
            h.ready(12, "Make the widgets faster");
            h.reaches(12, "factory:stuck").await;

            let stopped = only_session(&h, "fac/12-1");
            on_codex_on_the_worker(&h, "the stuck session", &stopped);
            let conversation = stopped.body.conversation.clone();
            assert!(conversation.is_some(), "{stopped:?}");
            let transcript = PathBuf::from(stopped.body.transcript.clone().unwrap());
            std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
            std::fs::write(&transcript, "{}\n").unwrap();

            h.script(12, &takes_its_prompt_and_reports(101));
            tokio::time::sleep(Duration::from_millis(1100)).await;
            h.github.comment_as(12, INSTRUCTOR, "Carry on, please.");
            h.reaches(12, "factory:pr-open").await;

            let made = h.workspaces_named("fac/12-1");
            assert_eq!(made.len(), 1, "the resume keeps the run's workspace");
            let resumed: Vec<_> = h
                .sessions_in(made[0].body.id)
                .into_iter()
                .filter(|session| session.body.resumed_from == Some(stopped.body.id))
                .collect();
            assert_eq!(resumed.len(), 1, "one resume of the stuck session");
            on_codex_on_the_worker(&h, "the resumed session", &resumed[0]);
            assert_eq!(resumed[0].body.conversation, conversation);
            h.no_unknown_calls();
        },
    );
}
