use foundry_proto::script::{SCRIPT_CONTRACT, ScriptManifest};
use uuid::Uuid;

use super::input::{Input, Press, PressedRun, Settings, settings};
use crate::git_auth::pull_url;
use crate::public_event::{CONTRACT, Payload, PublicEvent};

const PROJECT: &str = "shop";
const REPO: &str = "acme/shop";
const ISSUE: &str = "12";
const RUN: &str = "acme__shop__12__1";
const MACHINE: &str = "0b9f5c1e-7a52-4d0e-9d6b-1f3c2a4e5d60";
const HEAD: &str = "3f786850e387550fdab836ed7e6dc881de23001b";
const PULL_REQUEST: u64 = 57;
const LINK: &str = "https://foundry.example/?card=acme__shop__12__1";
const CODE: &str = "review-rounds-spent";

fn pull_request() -> String {
    pull_url(REPO, PULL_REQUEST)
}

pub(crate) fn event(manifest: &ScriptManifest, event: PublicEvent, set: &Settings) -> Input {
    let opened = !matches!(
        event,
        PublicEvent::RunClaimed
            | PublicEvent::RunNeedsInfo
            | PublicEvent::RunStuck
            | PublicEvent::BuildStarted
    );
    let on_a_head = matches!(
        event,
        PublicEvent::GatePassed
            | PublicEvent::GateFailed
            | PublicEvent::ReviewPassed
            | PublicEvent::ReviewFindings
            | PublicEvent::PullRequestReady
    );
    let seq = (1..)
        .zip(PublicEvent::ALL)
        .find_map(|(seq, one)| (one == event).then_some(seq))
        .unwrap_or(1);
    Input::Event {
        contract: SCRIPT_CONTRACT,
        event: Payload {
            contract: CONTRACT,
            id: format!("{RUN}/{MACHINE}/{seq}"),
            event,
            seq,
            at: "2027-01-04T09:30:00Z".into(),
            project: PROJECT.into(),
            repo: REPO.into(),
            issue: ISSUE.into(),
            run: RUN.into(),
            head: on_a_head.then(|| HEAD.into()),
            pull_request: opened.then(pull_request),
            code: (event == PublicEvent::RunStuck).then(|| CODE.into()),
            link: LINK.into(),
        },
        settings: settings(manifest, set),
    }
}

pub(crate) fn press(manifest: &ScriptManifest, action: &str, set: &Settings) -> Input {
    Input::Press {
        contract: SCRIPT_CONTRACT,
        action: Press {
            id: action.to_owned(),
            press: Uuid::new_v4().to_string(),
        },
        run: PressedRun {
            id: RUN.into(),
            project: PROJECT.into(),
            repo: REPO.into(),
            issue: ISSUE.into(),
            pull_request: Some(pull_request()),
            head: Some(HEAD.into()),
            link: LINK.into(),
        },
        settings: settings(manifest, set),
    }
}
