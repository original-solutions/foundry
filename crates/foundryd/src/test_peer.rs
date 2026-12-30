use std::collections::BTreeMap;
use std::time::Duration;

use foundry_proto::ids::MachineId;
use foundry_proto::messages::{PROTOCOL, PeerMessage};

use crate::sync::{Conn, Peers};

pub(crate) async fn hear(peers: &Peers, peer: MachineId) {
    let (ours, theirs) = Conn::pair();
    let accepting = tokio::spawn({
        let peers = peers.clone();
        async move { peers.accept(ours).await }
    });
    let hello = PeerMessage::Hello {
        protocol: PROTOCOL,
        machine: peer,
        versions: BTreeMap::new(),
        factory_versions: BTreeMap::new(),
        newer_kinds: None,
    };
    let nothing = PeerMessage::Records {
        protocol: PROTOCOL,
        records: Vec::new(),
    };
    for message in [hello, nothing] {
        theirs
            .send
            .send(serde_json::to_string(&message).unwrap())
            .await
            .unwrap();
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !peers.online().contains(&peer) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the peer was not heard"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    drop(theirs);
    accepting.await.unwrap();
}
