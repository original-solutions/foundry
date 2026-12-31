use super::*;

async fn accepting(daemon: &Daemon, path: &str, encodings: &[&str]) -> Reply {
    let host = daemon.host();
    let mut headers = vec![("Host", host.as_str())];
    headers.extend(encodings.iter().map(|value| ("Accept-Encoding", *value)));
    daemon.raw("GET", path, &headers, None).await
}

async fn script(daemon: &Daemon) -> String {
    let index = daemon.call("GET", "/", None).await;
    index
        .body
        .split("src=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("index.html loads a script")
        .to_owned()
}

fn length(reply: &Reply) -> usize {
    reply.header("content-length").unwrap().parse().unwrap()
}

#[tokio::test]
async fn a_script_is_sent_as_gzip_to_a_browser_that_accepts_it() {
    let daemon = Daemon::new(TURN).await;
    let script = script(&daemon).await;
    let plain = daemon.call("GET", &script, None).await;
    let zipped = accepting(&daemon, &script, &["gzip, deflate"]).await;

    assert_eq!(zipped.status, 200);
    assert_eq!(zipped.header("content-encoding"), Some("gzip"));
    assert_eq!(zipped.header("vary"), Some("Accept-Encoding"));
    assert_eq!(
        zipped.header("content-type"),
        Some("text/javascript; charset=utf-8")
    );
    for name in [
        "cache-control",
        "x-frame-options",
        "content-security-policy",
    ] {
        assert!(plain.header(name).is_some(), "{name}");
        assert_eq!(zipped.header(name), plain.header(name), "{name}");
    }
    assert!(
        length(&zipped) < length(&plain),
        "{} is not less than {}",
        length(&zipped),
        length(&plain)
    );
}

#[tokio::test]
async fn a_script_is_sent_plain_unless_gzip_is_accepted() {
    let daemon = Daemon::new(TURN).await;
    let script = script(&daemon).await;
    let embedded = crate::api::assets::WebAssets::get(script.trim_start_matches('/')).unwrap();
    let plain_answers: [&[&str]; 9] = [
        &[],
        &["br"],
        &["*"],
        &["gzip;q=0"],
        &["gzip;q=0.0"],
        &["gzip ; Q=0.000"],
        &["gzip;q=none"],
        &["not-gzip, gzipped"],
        &["br;q=1.0, gzip;q=0"],
    ];
    for encodings in plain_answers {
        let reply = accepting(&daemon, &script, encodings).await;
        assert_eq!(reply.status, 200, "{encodings:?}");
        assert_eq!(reply.header("content-encoding"), None, "{encodings:?}");
        assert_eq!(
            reply.header("vary"),
            Some("Accept-Encoding"),
            "{encodings:?}"
        );
        assert!(
            reply.body.as_bytes() == &embedded.data[..],
            "{encodings:?} does not get the plain bytes"
        );
    }

    let gzip_answers: [&[&str]; 4] = [
        &["GZIP;q=0.5"],
        &["br, gzip"],
        &["br", "gzip"],
        &["gzip ; q=0.001"],
    ];
    for encodings in gzip_answers {
        let reply = accepting(&daemon, &script, encodings).await;
        assert_eq!(
            reply.header("content-encoding"),
            Some("gzip"),
            "{encodings:?}"
        );
    }
}

#[tokio::test]
async fn a_page_is_never_compressed_and_a_missing_file_is_not_found() {
    let daemon = Daemon::new(TURN).await;
    let page = format!("/workspaces/{}", WorkspaceId::random());
    for path in ["/", page.as_str()] {
        for encodings in [&[][..], &["gzip"][..]] {
            let reply = accepting(&daemon, path, encodings).await;
            assert_eq!(reply.status, 200, "{path} {encodings:?}");
            assert_eq!(
                reply.header("content-encoding"),
                None,
                "{path} {encodings:?}"
            );
            assert_eq!(reply.header("vary"), None, "{path} {encodings:?}");
        }
    }
    let missing = accepting(&daemon, "/assets/none.js", &["gzip"]).await;
    assert_eq!(missing.status, 404, "{}", missing.body);
}
