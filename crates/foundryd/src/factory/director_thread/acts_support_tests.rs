use std::net::SocketAddr;

use foundry_proto::director_thread::{DirectorAnswer, DirectorWork};

use super::*;
use crate::api::test_secrets::Switch;
use crate::clock::FakeClock;
use crate::factory::Trackers;
use crate::factory::director_thread::press::Presses;
use crate::factory::director_thread::{Acted, DirectorThread};
use crate::factory::ledger::testing::{T0, shown, ticking};

pub(crate) async fn acted_on(
    store: Arc<Mutex<Store>>,
    me: MachineId,
    api: SocketAddr,
    item: Value,
) -> DirectorActionState {
    tokio::task::spawn_blocking(move || {
        let trackers = Trackers::new(Arc::new(Switch::default()), Arc::new(FakeClock::new()));
        let cards = Arc::new(Presses::new(api, store.clone(), trackers));
        let thread = DirectorThread::new(store.clone(), me, shown(), ticking(T0, 1000));
        let message = DirectorMessageId(uuid::Uuid::from_u128(1));
        thread.message(message, "unblock all stuck issues").unwrap();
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
                },
            )
            .unwrap();
        let mut acting = Acting::new(store.clone(), me, shown(), ticking(T0, 1000), cards);
        for _ in 0..5 {
            acting.turn().unwrap();
        }
        let actions = lock(&store).director_actions().unwrap();
        let results = Results::of(actions);
        let states: Vec<_> = results.records().map(|held| held.state.clone()).collect();
        assert_eq!(states.len(), 1, "{states:?}");
        states[0].clone()
    })
    .await
    .unwrap()
}
