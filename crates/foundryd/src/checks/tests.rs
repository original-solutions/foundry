use super::*;

mod package_file {
    use super::*;

    #[test]
    fn a_package_reads_its_file_and_network_and_secrets_may_be_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("plugin.json");
        std::fs::write(
            &file,
            r#"{"name":"semgrep","version":"1.4.0","contract":1,"stage":"review",
                "run":["./check","--fast"],"minutes":10,"network":true,"secrets":["TOKEN"]}"#,
        )
        .unwrap();
        assert_eq!(
            Package::read(dir.path()).unwrap(),
            Package {
                name: "semgrep".into(),
                version: "1.4.0".into(),
                contract: 1,
                stage: "review".into(),
                run: vec!["./check".into(), "--fast".into()],
                minutes: 10,
                network: true,
                secrets: vec!["TOKEN".into()],
            }
        );
        std::fs::write(
            &file,
            r#"{"name":"a","version":"1","contract":1,"stage":"review","run":["./c"],"minutes":1}"#,
        )
        .unwrap();
        let read = Package::read(dir.path()).unwrap();
        assert!(!read.network);
        assert!(read.secrets.is_empty());
    }

    #[test]
    fn a_package_with_no_file_or_a_broken_one_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let error = Package::read(dir.path()).unwrap_err();
        assert!(error.contains("plugin.json"), "{error}");
        std::fs::write(dir.path().join("plugin.json"), "{").unwrap();
        let error = Package::read(dir.path()).unwrap_err();
        assert!(error.contains("plugin.json"), "{error}");
    }
}

mod answers {
    use serde_json::{Value, json};

    use super::*;

    const HEAD: &str = "abc";

    fn read(value: &Value) -> Result<Vec<Finding>, Reason> {
        answer::read(value.to_string().as_bytes(), HEAD)
    }

    fn findings(count: usize) -> Value {
        let list: Vec<Value> = (0..count)
            .map(|n| json!({"id": n.to_string(), "title": "t"}))
            .collect();
        json!({"contract": 1, "head": HEAD, "result": "findings", "findings": list})
    }

    #[test]
    fn a_pass_has_no_findings_and_findings_keep_what_they_say() {
        let pass = json!({"contract": 1, "head": HEAD, "result": "pass", "findings": []});
        assert_eq!(read(&pass), Ok(Vec::new()));
        let pass = json!({"contract": 1, "head": HEAD, "result": "pass"});
        assert_eq!(read(&pass), Ok(Vec::new()));
        let found = json!({"contract": 1, "head": HEAD, "result": "findings", "new": 1,
            "findings": [{"id": "a", "path": "src/db.rs", "line": 41, "title": "t", "fix": "f"},
                         {"id": "b", "title": "u"}]});
        assert_eq!(
            read(&found),
            Ok(vec![
                Finding {
                    id: "a".into(),
                    path: Some("src/db.rs".into()),
                    line: Some(41),
                    title: "t".into(),
                    fix: Some("f".into()),
                },
                Finding {
                    id: "b".into(),
                    path: None,
                    line: None,
                    title: "u".into(),
                    fix: None,
                },
            ])
        );
    }

    #[test]
    fn fifty_findings_are_taken_and_one_more_is_not() {
        assert_eq!(read(&findings(50)).unwrap().len(), 50);
        assert_eq!(read(&findings(51)), Err(Reason::TooManyFindings));
    }

    #[test]
    fn each_wrong_answer_has_its_own_reason() {
        let one = json!([{"id": "a", "title": "t"}]);
        for (value, reason) in [
            (
                json!({"contract": 2, "head": HEAD, "result": "new"}),
                Reason::WrongContract,
            ),
            (
                json!({"contract": 1, "head": "abd", "result": "pass"}),
                Reason::WrongHead,
            ),
            (
                json!({"contract": 1, "head": HEAD, "result": "pass", "findings": one}),
                Reason::PassWithFindings,
            ),
            (findings(0), Reason::FindingsEmpty),
            (
                json!({"contract": 1, "head": HEAD, "result": "findings"}),
                Reason::FindingsEmpty,
            ),
            (
                json!({"contract": 1, "head": HEAD, "result": "maybe"}),
                Reason::AnswerInvalid,
            ),
            (
                json!({"head": HEAD, "result": "pass"}),
                Reason::AnswerInvalid,
            ),
            (
                json!({"contract": 1, "result": "pass"}),
                Reason::AnswerInvalid,
            ),
            (json!({"contract": 1, "head": HEAD}), Reason::AnswerInvalid),
            (json!([]), Reason::AnswerInvalid),
            (
                json!({"contract": 1, "head": HEAD, "result": "findings",
                       "findings": [{"id": " ", "title": "t"}]}),
                Reason::AnswerInvalid,
            ),
            (
                json!({"contract": 1, "head": HEAD, "result": "findings",
                       "findings": [{"id": "a", "title": ""}]}),
                Reason::AnswerInvalid,
            ),
        ] {
            assert_eq!(read(&value), Err(reason), "{value}");
        }
        for text in ["", "pass", "{} {}"] {
            assert_eq!(
                answer::read(text.as_bytes(), HEAD),
                Err(Reason::AnswerInvalid),
                "{text}"
            );
        }
    }

    #[test]
    fn each_reason_has_a_fixed_code() {
        let codes: Vec<Value> = [
            Reason::SandboxUnavailable,
            Reason::SecretMissing,
            Reason::TimedOut,
            Reason::OutputTooLarge,
            Reason::ExitStatus,
            Reason::AnswerInvalid,
            Reason::WrongContract,
            Reason::WrongStage,
            Reason::WrongHead,
            Reason::PassWithFindings,
            Reason::FindingsEmpty,
            Reason::TooManyFindings,
        ]
        .iter()
        .map(|reason| serde_json::to_value(reason).unwrap())
        .collect();
        assert_eq!(
            codes,
            [
                "sandbox_unavailable",
                "secret_missing",
                "timed_out",
                "output_too_large",
                "exit_status",
                "answer_invalid",
                "wrong_contract",
                "wrong_stage",
                "wrong_head",
                "pass_with_findings",
                "findings_empty",
                "too_many_findings",
            ]
        );
    }
}

mod the_cage {
    use std::os::unix::fs::symlink;

    use super::cage::{Cage, arguments};
    use super::*;

    fn system() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for folder in ["usr/bin", "lib64", "etc", "home/someone"] {
            std::fs::create_dir_all(root.path().join(folder)).unwrap();
        }
        symlink("usr/bin", root.path().join("bin")).unwrap();
        root
    }

    fn told(proxy: Option<&Path>) -> Vec<String> {
        let root = system();
        arguments(
            &Cage {
                folder: Path::new("/data/plugins/semgrep"),
                checkout: Path::new("/data/copy/tree"),
                diff: Path::new("/data/copy/diff"),
                starter: Path::new("/opt/foundryd"),
                proxy,
                run: &["./check".into(), "--bind".into(), "$(id)".into()],
            },
            root.path(),
        )
        .into_iter()
        .map(|argument| argument.into_string().unwrap())
        .collect()
    }

    fn mounts(told: &[String]) -> Vec<(String, String, String)> {
        let end = told.iter().position(|word| word == "--").unwrap();
        told[..end]
            .windows(3)
            .filter(|words| words[0].contains("bind"))
            .map(|words| (words[0].clone(), words[1].clone(), words[2].clone()))
            .collect()
    }

    #[test]
    fn every_bind_is_read_only_and_is_one_the_spec_lists() {
        let told = told(None);
        let system = [
            "/usr",
            "/lib64",
            "/etc/ld.so.cache",
            "/etc/alternatives",
            "/etc/ssl/certs",
            "/etc/ssl/openssl.cnf",
            "/etc/pki/tls/certs",
            "/etc/pki/ca-trust/extracted",
        ];
        let mut own = Vec::new();
        for (kind, from, to) in mounts(&told) {
            assert!(kind.starts_with("--ro-bind"), "{kind} {from} {to}");
            if system.contains(&to.as_str()) {
                assert_eq!(from, to);
            } else {
                own.push((from, to));
            }
        }
        let pair = |from: &str, to: &str| (from.to_owned(), to.to_owned());
        assert_eq!(
            own,
            [
                pair("/data/plugins/semgrep", "/check"),
                pair("/data/copy/tree", "/checkout"),
                pair("/data/copy/diff", "/diff"),
                pair("/opt/foundryd", "/run/foundryd"),
            ]
        );
        assert!(
            told.windows(3)
                .any(|w| w == ["--symlink", "usr/bin", "/bin"])
        );
    }

    #[test]
    fn it_has_its_own_namespaces_and_dies_with_the_daemon() {
        let told = told(None);
        for word in [
            "--unshare-all",
            "--unshare-user",
            "--die-with-parent",
            "--new-session",
        ] {
            assert!(told.contains(&word.to_owned()), "{word}");
        }
        assert!(!told.contains(&"--share-net".to_owned()));
        for made in [
            ["--tmpfs", "/tmp"],
            ["--tmpfs", "/home/check"],
            ["--proc", "/proc"],
            ["--dev", "/dev"],
            ["--remount-ro", "/"],
            ["--chdir", "/check"],
        ] {
            assert!(told.windows(2).any(|words| words == made), "{made:?}");
        }
        for folder in ["/tmp", "/home/check"] {
            let made = ["--size", "1073741824", "--tmpfs", folder];
            assert!(told.windows(4).any(|words| words == made), "{made:?}");
        }
    }

    #[test]
    fn the_command_comes_last_word_for_word_and_the_socket_only_with_a_network() {
        let without = told(None);
        let tail = [
            "--",
            "/run/foundryd",
            "check-start",
            "--",
            "./check",
            "--bind",
            "$(id)",
        ];
        assert!(without.ends_with(&tail.map(str::to_owned)), "{without:?}");
        assert!(!without.iter().any(|word| word.contains("proxy")));
        let with = told(Some(Path::new("/data/s/1/p")));
        let tail = [
            "--",
            "/run/foundryd",
            "check-start",
            "--proxy",
            "/run/proxy",
            "--",
            "./check",
            "--bind",
            "$(id)",
        ];
        assert!(with.ends_with(&tail.map(str::to_owned)), "{with:?}");
        assert!(mounts(&with).contains(&(
            "--ro-bind".into(),
            "/data/s/1/p".into(),
            "/run/proxy".into()
        )));
    }
}

mod hiding {
    use super::*;

    #[test]
    fn output_cut_at_the_limit_keeps_no_part_of_a_secret() {
        for (printed, kept) in [
            ("said K9v-Tq27-L", "said ***"),
            ("said xK9v-Tq27x", "said ***"),
            ("said K9v-join", "said ***"),
            ("said short-w", "said ***"),
            ("said aXbYbZ", "said ***"),
            ("said short-word", "said ***"),
            ("said K9v-join more", "said *** more"),
        ] {
            let values = [
                "K9v-Tq27-Lm4",
                "xK9v-Tq27x",
                "K9v-join",
                "join-Zr81",
                "short-word",
                "short-w",
                "aXbY",
                "YbZq",
            ];
            let secrets = values.iter().map(|value| (*value, *value)).collect();
            let text = Hidden::of(&secrets).text(printed.as_bytes(), true);
            assert_eq!(text, kept, "{printed}");
        }
    }

    #[test]
    fn output_that_ended_by_itself_is_kept_to_its_last_character() {
        let secrets = [("A", "xK9v-Tq27x"), ("B", "é9v-Tq27é")].into();
        let hidden = Hidden::of(&secrets);
        assert_eq!(hidden.text(b"said xK9v-Tq27x", false), "said ***");
        assert_eq!(hidden.text("said é9v-Tq27é".as_bytes(), false), "said ***");
        assert_eq!(hidden.text(b"a box", false), "a box");
        assert_eq!(hidden.text("said é9v-Tq27é".as_bytes(), true), "said ***");
        assert_eq!(
            hidden.text(&"said é9v-Tq27é".as_bytes()[..14], true),
            "said ***"
        );
        assert_eq!(hidden.text(&"said é".as_bytes()[..6], true), "said ");
    }

    #[test]
    fn output_cut_inside_a_wrapped_or_coloured_secret_keeps_no_part_of_it() {
        let secrets = [("A", "K9v-Tq27-Lm4-Zr81-Wp6K")].into();
        let hidden = Hidden::of(&secrets);
        for (printed, kept) in [
            ("K9", "***"),
            ("said K9v-Tq27\n-Lm4", "said ***"),
            ("said K9v-Tq27-\n", "said ***"),
            ("said K9v-Tq27-Lm4\n-Zr81-Wp6K", "said ***"),
            ("said K9v-\u{1b}[31mTq27", "said ***"),
            ("said K9v-\u{1b}[31m", "said ***"),
            ("said K9v-\u{1b}[3", "said ***"),
            ("said K9v-\u{9b}3", "said ***"),
            ("said K9v-\u{1b}]8;;x", "said ***"),
            ("said K9v-\u{1b}]8;;x\u{1b}", "said ***"),
            ("said K9v-\u{9d}8;;x", "said ***"),
            ("said K9v-Tq28", "said K9v-Tq28"),
            ("said \u{1b}[31mred", "said \u{1b}[31mred"),
        ] {
            let text = hidden.text(printed.as_bytes(), true);
            assert_eq!(text, kept, "{printed:?}");
        }
    }

    #[test]
    fn a_cut_coloured_secret_that_repeats_its_own_start_is_hidden_from_its_first_character() {
        let secrets = [("A", "K9v-Tq27-K9v-Zr81")].into();
        let text = Hidden::of(&secrets).text(b"said K9v-\x1b[31mTq27-K9v-", true);
        assert_eq!(text, "said ***");
    }
}

mod the_proxy {
    use std::collections::BTreeSet;
    use std::io::{self, Read as _, Write as _};
    use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
    use std::os::unix::fs::PermissionsExt as _;
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, mpsc};
    use std::time::Duration;

    use super::proxy::{Proxy, Reach, is_refused};
    use super::*;

    const PUBLIC: &str = "93.184.216.34";
    const OWN: &str = "203.0.114.9";

    fn own() -> BTreeSet<IpAddr> {
        ["203.0.114.9", "2a01:4f8::9"]
            .map(|ip| ip.parse().unwrap())
            .into()
    }

    #[test]
    fn each_address_that_is_not_the_open_internet_is_refused() {
        for ip in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "100.64.0.1",
            "100.127.255.254",
            "127.0.0.1",
            "127.9.9.9",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.254",
            "192.0.0.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.19.255.254",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "203.0.114.9",
            "2a01:4f8::9",
            "::",
            "::1",
            "fe80::1",
            "fec0::1",
            "fc00::1",
            "fd7a:115c:a1e0::1",
            "ff02::1",
            "::ffff:93.184.216.34",
            "::ffff:127.0.0.1",
            "::ffff:0:93.184.216.34",
            "::93.184.216.34",
            "64:ff9b::5db8:d822",
            "64:ff9b:1::5db8:d822",
            "2002:5db8:d822::1",
            "2001:0:5db8:d822::1",
            "2a00:1450::5efe:5db8:d822",
            "2a00:1450::200:5efe:5db8:d822",
        ] {
            assert!(is_refused(ip.parse().unwrap(), &own()), "{ip}");
        }
    }

    #[test]
    fn an_address_on_the_open_internet_is_not_refused() {
        for ip in [
            PUBLIC,
            "9.255.255.255",
            "11.0.0.1",
            "100.63.255.255",
            "100.128.0.1",
            "172.15.0.1",
            "172.32.0.1",
            "192.0.1.1",
            "192.167.0.1",
            "198.17.0.1",
            "198.20.0.1",
            "203.0.114.10",
            "223.255.255.255",
            "2001:4860:4860::8888",
            "2606:4700::1111",
        ] {
            assert!(!is_refused(ip.parse().unwrap(), &own()), "{ip}");
        }
    }

    #[test]
    fn the_addresses_of_this_machine_hold_loopback_and_the_one_it_sends_from() {
        let own = (Reach::of_this_machine().own)().unwrap();
        assert!(own.contains(&"127.0.0.1".parse().unwrap()), "{own:?}");
        let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
        match socket.connect("192.0.2.1:9") {
            Ok(()) => {
                let from = socket.local_addr().unwrap().ip();
                assert!(own.contains(&from), "{from} {own:?}");
            }
            Err(error) => assert_eq!(error.kind(), io::ErrorKind::NetworkUnreachable),
        }
    }

    struct World {
        reach: Reach,
        dialled: Arc<Mutex<Vec<SocketAddr>>>,
        asked: Arc<AtomicUsize>,
        server: TcpListener,
        scratch: tempfile::TempDir,
    }

    fn world(answers: &'static [&'static str]) -> World {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = server.local_addr().unwrap();
        let dialled = Arc::new(Mutex::new(Vec::new()));
        let asked = Arc::new(AtomicUsize::new(0));
        let reach = Reach {
            resolve: Arc::new({
                let asked = asked.clone();
                move |_, port| {
                    asked.fetch_add(1, Ordering::SeqCst);
                    Ok(answers
                        .iter()
                        .map(|ip| SocketAddr::new(ip.parse().unwrap(), port))
                        .collect())
                }
            }),
            dial: Arc::new({
                let dialled = dialled.clone();
                move |to| {
                    dialled.lock().unwrap().push(to);
                    TcpStream::connect(at)
                }
            }),
            own: Arc::new(|| Some(own())),
        };
        World {
            reach,
            dialled,
            asked,
            server,
            scratch: tempfile::tempdir_in(crate::test_temp::test_temp_root()).unwrap(),
        }
    }

    impl World {
        fn proxy(&self) -> Proxy {
            Proxy::start(self.scratch.path(), self.reach.clone()).unwrap()
        }

        fn dialled(&self) -> Vec<String> {
            let dialled = self.dialled.lock().unwrap();
            dialled.iter().map(ToString::to_string).collect()
        }
    }

    fn open(proxy: &Proxy, request: &[u8]) -> UnixStream {
        let mut stream = UnixStream::connect(proxy.socket()).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        stream.write_all(request).unwrap();
        stream
    }

    fn all(stream: &mut UnixStream) -> String {
        let mut text = Vec::new();
        let _ = stream.read_to_end(&mut text);
        String::from_utf8_lossy(&text).into_owned()
    }

    fn some(stream: &mut impl io::Read, count: usize) -> Vec<u8> {
        let mut bytes = vec![0; count];
        stream.read_exact(&mut bytes).unwrap();
        bytes
    }

    #[test]
    fn plain_http_reaches_the_judged_address_as_one_request_of_its_own() {
        let world = world(&[PUBLIC]);
        let proxy = world.proxy();
        let mut client = open(
            &proxy,
            b"POST http://example.com/a?b=1 HTTP/1.1\r\nHost: other\r\nProxy-Authorization: x\r\n\
              Proxy-Connection: keep-alive\r\nConnection: keep-alive\r\nUpgrade: raw\r\n\
              Content-Length: 4\r\nX-Kept: yes\r\n\r\nbody",
        );
        let (mut served, _) = world.server.accept().unwrap();
        let want = "POST /a?b=1 HTTP/1.1\r\nHost: example.com\r\nConnection: close\r\n\
                    Content-Length: 4\r\nX-Kept: yes\r\n\r\nbody";
        assert_eq!(some(&mut served, want.len()), want.as_bytes());
        served.write_all(b"HTTP/1.1 204 No\r\n\r\n").unwrap();
        served.shutdown(Shutdown::Both).unwrap();
        assert_eq!(all(&mut client), "HTTP/1.1 204 No\r\n\r\n");
        assert_eq!(world.dialled(), ["93.184.216.34:80"]);
        assert_eq!(world.asked.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn https_is_a_tunnel_that_carries_only_tls() {
        let world = world(&[PUBLIC]);
        let proxy = world.proxy();
        let mut client = open(&proxy, b"CONNECT example.com:443 HTTP/1.1\r\n\r\n");
        let ok = "HTTP/1.1 200 Connection established\r\n\r\n";
        assert_eq!(some(&mut client, ok.len()), ok.as_bytes());
        client.write_all(&[0x16, 3, 1, 7, 7]).unwrap();
        let (mut served, _) = world.server.accept().unwrap();
        assert_eq!(some(&mut served, 5), [0x16, 3, 1, 7, 7]);
        served.write_all(b"back").unwrap();
        assert_eq!(some(&mut client, 4), b"back");
        assert_eq!(world.dialled(), ["93.184.216.34:443"]);

        let mut client = open(
            &proxy,
            b"CONNECT example.com:443 HTTP/1.1\r\n\r\nSSH-2.0-x\r\n",
        );
        let (mut served, _) = world.server.accept().unwrap();
        let mut got = Vec::new();
        served.read_to_end(&mut got).unwrap();
        assert_eq!(got, b"");
        assert_eq!(all(&mut client), ok);
    }

    #[test]
    fn a_name_with_one_refused_address_is_refused_and_nothing_is_dialled() {
        for answers in [
            &[PUBLIC, "10.0.0.1"][..],
            &["10.0.0.1", PUBLIC],
            &[PUBLIC, "::ffff:8.8.8.8"],
            &[OWN],
        ] {
            let world = world(answers);
            let proxy = world.proxy();
            for request in [
                &b"CONNECT example.com:443 HTTP/1.1\r\n\r\n"[..],
                b"GET http://example.com/ HTTP/1.1\r\n\r\n",
            ] {
                let said = all(&mut open(&proxy, request));
                assert!(said.starts_with("HTTP/1.1 403 "), "{answers:?} {said}");
                assert!(!said.contains("10.0.0.1"), "{said}");
            }
            assert!(world.dialled().is_empty(), "{answers:?}");
        }
    }

    #[test]
    fn an_address_written_as_a_number_is_judged_without_a_lookup() {
        let world = world(&[PUBLIC]);
        let proxy = world.proxy();
        for host in [
            "127.0.0.1",
            "0",
            "2130706433",
            "0x7f.1",
            "[::1]",
            "[::]",
            OWN,
        ] {
            for request in [
                format!("GET http://{host}/ HTTP/1.1\r\n\r\n"),
                format!("CONNECT {host}:443 HTTP/1.1\r\n\r\n"),
            ] {
                let said = all(&mut open(&proxy, request.as_bytes()));
                assert!(said.starts_with("HTTP/1.1 403 "), "{request} {said}");
            }
        }
        assert_eq!(world.asked.load(Ordering::SeqCst), 0);
        assert!(world.dialled().is_empty());
    }

    #[test]
    fn what_is_not_http_or_https_on_its_own_port_is_refused() {
        let world = world(&[PUBLIC]);
        let proxy = world.proxy();
        for (request, code) in [
            ("CONNECT example.com:22 HTTP/1.1\r\n\r\n", "403"),
            ("CONNECT example.com:80 HTTP/1.1\r\n\r\n", "403"),
            ("GET http://example.com:25/ HTTP/1.1\r\n\r\n", "403"),
            ("GET ftp://example.com/ HTTP/1.1\r\n\r\n", "400"),
            ("GET https://example.com/ HTTP/1.1\r\n\r\n", "400"),
            ("GET / HTTP/1.1\r\nHost: example.com\r\n\r\n", "400"),
            ("CONNECT a@example.com:443 HTTP/1.1\r\n\r\n", "400"),
            ("CONNECT example.com:443/x HTTP/1.1\r\n\r\n", "400"),
            ("GET http://example.com/ SMTP\r\n\r\n", "400"),
            ("GET http://example.com/ HTTP/1.1\r\n folded\r\n\r\n", "400"),
            (
                "GET http://example.com/ HTTP/1.1\r\nA: b\nC: d\r\n\r\n",
                "400",
            ),
            ("hello\r\n\r\n", "400"),
        ] {
            let said = all(&mut open(&proxy, request.as_bytes()));
            assert!(
                said.starts_with(&format!("HTTP/1.1 {code} ")),
                "{request} {said}"
            );
        }
        let long = format!("GET http://example.com/{} HTTP/1.1\r\n", "a".repeat(70_000));
        let said = all(&mut open(&proxy, long.as_bytes()));
        assert!(said.starts_with("HTTP/1.1 400 "), "{said}");
        assert!(world.dialled().is_empty());
    }

    #[test]
    fn a_machine_that_cannot_list_its_addresses_lets_nothing_out() {
        let mut world = world(&[PUBLIC]);
        world.reach.own = Arc::new(|| None);
        let proxy = world.proxy();
        let said = all(&mut open(
            &proxy,
            b"GET http://example.com/ HTTP/1.1\r\n\r\n",
        ));
        assert!(said.starts_with("HTTP/1.1 403 "), "{said}");
        assert!(world.dialled().is_empty());
    }

    #[test]
    fn a_name_that_does_not_resolve_and_a_server_that_does_not_answer_are_a_bad_gateway() {
        let mut world = world(&[PUBLIC]);
        world.reach.dial = Arc::new(|_| Err(io::ErrorKind::ConnectionRefused.into()));
        let proxy = world.proxy();
        let said = all(&mut open(
            &proxy,
            b"GET http://example.com/ HTTP/1.1\r\n\r\n",
        ));
        assert!(said.starts_with("HTTP/1.1 502 "), "{said}");
        drop(proxy);
        world.reach.resolve = Arc::new(|_, _| Err(io::ErrorKind::NotFound.into()));
        let proxy = world.proxy();
        let said = all(&mut open(
            &proxy,
            b"GET http://example.com/ HTTP/1.1\r\n\r\n",
        ));
        assert!(said.starts_with("HTTP/1.1 502 "), "{said}");
    }

    #[test]
    fn dropping_the_proxy_ends_its_tunnels_and_removes_its_folder() {
        let world = world(&[PUBLIC]);
        let proxy = world.proxy();
        let mut client = open(&proxy, b"CONNECT example.com:443 HTTP/1.1\r\n\r\n");
        let ok = "HTTP/1.1 200 Connection established\r\n\r\n";
        some(&mut client, ok.len());
        client.write_all(&[0x16, 3, 1]).unwrap();
        let (mut served, _) = world.server.accept().unwrap();
        served
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        some(&mut served, 3);
        assert_eq!(std::fs::read_dir(world.scratch.path()).unwrap().count(), 1);
        drop(proxy);
        assert_eq!(served.read(&mut [0; 8]).unwrap(), 0);
        assert_eq!(all(&mut client), "");
        assert_eq!(std::fs::read_dir(world.scratch.path()).unwrap().count(), 0);
    }

    #[test]
    fn dropping_the_proxy_hangs_up_on_a_client_that_has_not_finished_asking() {
        let world = world(&[PUBLIC]);
        let proxy = world.proxy();
        let mut waiting = open(&proxy, b"CONNECT example.com:443 HTTP/1.1\r\n");
        let later = all(&mut open(&proxy, b"hello\r\n\r\n"));
        assert!(later.starts_with("HTTP/1.1 400 "), "{later}");
        drop(proxy);
        assert_eq!(all(&mut waiting), "");
    }

    fn answer(proxy: &Proxy, request: &[u8]) -> String {
        let mut stream = open(proxy, b"");
        let _ = stream.write_all(request);
        all(&mut stream)
    }

    #[test]
    fn a_client_past_the_sixty_fourth_is_hung_up_on_until_one_leaves() {
        let world = world(&[PUBLIC]);
        let proxy = world.proxy();
        let mut waiting: Vec<_> = (0..64)
            .map(|_| open(&proxy, b"CONNECT example.com:443 HTTP/1.1\r\n"))
            .collect();
        let past = answer(&proxy, b"CONNECT example.com:443 HTTP/1.1\r\n\r\n");
        assert_eq!(past, "");
        assert!(world.dialled().is_empty());
        waiting.pop();
        let answered = (0..200).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            answer(&proxy, b"hello\r\n\r\n").starts_with("HTTP/1.1 400 ")
        });
        assert!(answered, "no place was given back");
    }

    #[test]
    fn a_request_that_is_over_gives_its_place_back() {
        let world = world(&[PUBLIC]);
        let proxy = world.proxy();
        for count in 0..100 {
            let said = answer(&proxy, b"hello\r\n\r\n");
            assert!(said.starts_with("HTTP/1.1 400 "), "{count}: {said}");
        }
    }

    #[test]
    fn a_server_reached_after_the_proxy_is_dropped_is_sent_nothing() {
        let mut world = world(&[PUBLIC]);
        let at = world.server.local_addr().unwrap();
        let (dialling, has_dialled) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let released = Mutex::new(released);
        world.reach.dial = Arc::new(move |_| {
            dialling.send(()).unwrap();
            released.lock().unwrap().recv().unwrap();
            TcpStream::connect(at)
        });
        let proxy = world.proxy();
        let _client = open(&proxy, b"GET http://example.com/ HTTP/1.1\r\n\r\n");
        has_dialled.recv_timeout(Duration::from_secs(20)).unwrap();
        drop(proxy);
        release.send(()).unwrap();
        let (mut served, _) = world.server.accept().unwrap();
        served
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        assert_eq!(served.read(&mut [0; 8]).unwrap(), 0);
    }

    #[test]
    fn a_name_with_two_addresses_is_reached_at_the_second_when_the_first_does_not_answer() {
        let mut world = world(&[PUBLIC, "93.184.216.35"]);
        let reached = world.reach.dial.clone();
        world.reach.dial = Arc::new(move |to| {
            let server = reached(to)?;
            if to.ip().to_string() == PUBLIC {
                return Err(io::ErrorKind::ConnectionRefused.into());
            }
            Ok(server)
        });
        let proxy = world.proxy();
        let mut client = open(&proxy, b"CONNECT example.com:443 HTTP/1.1\r\n\r\n");
        let ok = "HTTP/1.1 200 Connection established\r\n\r\n";
        assert_eq!(some(&mut client, ok.len()), ok.as_bytes());
        assert_eq!(world.dialled(), ["93.184.216.34:443", "93.184.216.35:443"]);
        assert_eq!(world.asked.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_folder_the_proxy_cannot_remove_is_logged() {
        let world = world(&[PUBLIC]);
        let proxy = world.proxy();
        let closed = |mode| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(world.scratch.path(), mode).unwrap();
        };
        closed(0o500);
        let logged = crate::test_log::Logged::default();
        let guard = logged.capture();
        drop(proxy);
        drop(guard);
        closed(0o700);
        let text = logged.text();
        assert!(
            text.contains("cannot remove a check's proxy folder"),
            "{text}"
        );
    }
}
