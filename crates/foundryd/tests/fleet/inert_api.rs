use std::path::Path;
use std::sync::{Arc, Mutex};

use foundry_proto::ids::MachineId;
use foundryd::api::Api;
use foundryd::sessions::{self, Sessions};
use foundryd::store::Store;
use foundryd::sync::Peers;
use foundryd::terminals::Terminals;
use foundryd::workspaces::Workspaces;

pub fn inert_api(me: MachineId, store: Arc<Mutex<Store>>, peers: Peers, data: &Path) -> Api {
    let terminals = Arc::new(Terminals::new(
        me,
        store.clone(),
        data,
        data.join("foundry-holder"),
    ));
    let workspaces = Arc::new(Workspaces::new(me, store.clone(), data, terminals.clone()));
    let sessions = Arc::new(Sessions::new(
        me,
        store.clone(),
        terminals.clone(),
        data,
        sessions::Config {
            codex: vec!["codex".into()],
            agy: vec!["agy".into()],
            grok: vec!["grok".into()],
            foundryd: "foundryd".into(),
            claude: vec!["false".into()],
            claude_json: data.join(".claude.json"),
            hook_port: 9,
            gateway_url: Some("http://127.0.0.1:9/gateway".into()),
            sandbox: None,
        },
    ));
    Api::new(store, peers, terminals, workspaces, sessions, Vec::new())
}
