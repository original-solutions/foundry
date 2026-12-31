use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::*;

async fn answered(at: std::net::SocketAddr, path: &str, bytes: usize) -> String {
    let mut to = TcpStream::connect(at).await.unwrap();
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: {at}\r\nX-Foundry-Carried: 1\r\n\
         Content-Type: application/json\r\nContent-Length: {bytes}\r\nConnection: close\r\n\r\n"
    );
    to.write_all(head.as_bytes()).await.unwrap();
    let (mut from, mut to) = to.into_split();
    let sends = tokio::spawn(async move {
        let _ = to.write_all(&vec![b'x'; bytes]).await;
        to
    });
    let mut said = Vec::new();
    let _ = from.read_to_end(&mut said).await;
    drop(sends);
    let said = String::from_utf8_lossy(&said);
    said.split(' ').nth(1).unwrap_or_default().to_owned()
}

#[tokio::test]
async fn a_message_of_more_than_two_megabytes_reaches_the_director_s_machine() {
    let dir = tempfile::tempdir().unwrap();
    let api = super::review_session::api(dir.path());
    let me = api.peers.me();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let app = worker().with_state(api);
    let serving = tokio::spawn(async move { axum::serve(listener, app).await });
    let limit = crate::api::carry::CARRIED_FILE;

    for part in ["start", "send"] {
        let path = format!("/api/machines/{me}/director-thread/{part}");
        let small = answered(at, &path, 16).await;
        assert!(small.starts_with('4') && small != "413", "{part}: {small}");
        assert_eq!(answered(at, &path, limit).await, small, "{part}");
        assert_eq!(answered(at, &path, limit + 1).await, "413", "{part}");
    }
    serving.abort();
}
