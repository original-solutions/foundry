use std::net::SocketAddr;
use std::panic::{AssertUnwindSafe, catch_unwind};

use foundry_proto::director_thread::{DirectorAnswer, DirectorWork};

use super::*;
use crate::api::test_secrets::Switch;
use crate::clock::FakeClock;
use crate::factory::Trackers;
use crate::factory::director_thread::press::Presses;
use crate::factory::director_thread::{Acted, DirectorThread};
use crate::factory::ledger::testing::{T0, shown, ticking};

const DIED: &str = "the coordinator stopped after its press";

struct Dying(Arc<dyn Cards>);

impl Cards for Dying {
    fn press(&self, path: &str, body: Option<&Value>) -> Pressed {
        self.0.press(path, body);
        std::panic::panic_any(DIED)
    }

    fn labels(&self, repo: &str, issue: IssueKey) -> Option<Vec<String>> {
        self.0.labels(repo, issue)
    }
}

fn presses(store: &Arc<Mutex<Store>>, api: SocketAddr) -> Arc<dyn Cards> {
    let trackers = Trackers::new(Arc::new(Switch::default()), Arc::new(FakeClock::new()));
    Arc::new(Presses::new(api, store.clone(), trackers))
}

fn acting(store: &Arc<Mutex<Store>>, me: MachineId, cards: Arc<dyn Cards>) -> Acting {
    Acting::new(store.clone(), me, shown(), ticking(T0, 1000), cards)
}

fn one_state(store: &Arc<Mutex<Store>>) -> DirectorActionState {
    let results = Results::of(lock(store).director_actions().unwrap());
    let states: Vec<_> = results.records().map(|held| held.state.clone()).collect();
    assert_eq!(states.len(), 1, "{states:?}");
    states[0].clone()
}

pub(crate) fn replied(store: &Arc<Mutex<Store>>, me: MachineId, said: &str, item: &Value) {
    let thread = DirectorThread::new(store.clone(), me, shown(), ticking(T0, 1000));
    let message = DirectorMessageId(uuid::Uuid::from_u128(1));
    thread.message(message, said).unwrap();
    let listed = listed(&format!("On it.\n\n```actions\n[{item}]\n```"));
    thread
        .reply_with(
            message,
            DirectorAnswer::Answered { text: listed.text },
            None::<DirectorWork>,
            Acted {
                actions: listed.actions,
                left: listed.left,
                follow_up: false,
                decision: None,
            },
        )
        .unwrap();
}

pub(crate) async fn died_after_its_press(store: Arc<Mutex<Store>>, me: MachineId, api: SocketAddr) {
    tokio::task::spawn_blocking(move || {
        let mut acting = acting(&store, me, Arc::new(Dying(presses(&store, api))));
        let died = catch_unwind(AssertUnwindSafe(|| acting.turn())).unwrap_err();
        assert_eq!(died.downcast_ref::<&str>(), Some(&DIED));
        assert_eq!(one_state(&store), DirectorActionState::Asked);
    })
    .await
    .unwrap()
}

pub(crate) async fn took_over(
    store: Arc<Mutex<Store>>,
    me: MachineId,
    api: SocketAddr,
) -> DirectorActionState {
    tokio::task::spawn_blocking(move || {
        let mut acting = acting(&store, me, presses(&store, api));
        for _ in 0..5 {
            acting.turn().unwrap();
        }
        one_state(&store)
    })
    .await
    .unwrap()
}

pub(crate) async fn acted_on(
    store: Arc<Mutex<Store>>,
    me: MachineId,
    api: SocketAddr,
    item: Value,
) -> DirectorActionState {
    replied(&store, me, "unblock all stuck issues", &item);
    took_over(store, me, api).await
}
