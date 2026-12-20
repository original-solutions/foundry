#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use ring::signature::{ED25519, UnparsedPublicKey};

    use super::*;
    use crate::clock::FakeClock;
    use crate::secrets::MemorySecrets;
    use crate::test_log::Logged;

    const GATEWAY: &str = "https://gw.example";
    const SENTINEL_MESSAGE: &str = "sentinel-message-text-7f3a";

    fn machine_keys() -> Keys {
        Keys::open(Arc::new(MemorySecrets::default())).unwrap()
    }

    fn fsk(c: char) -> String {
        format!("fsk_{}", c.to_string().repeat(43))
    }

    fn issued_body(key: &str, ttl: u64, epoch: u64) -> Vec<u8> {
        format!(
            r#"{{"key":"{key}","expires_at":"2026-12-20T12:00:00Z","ttl_seconds":{ttl},"epoch":{epoch}}}"#
        )
        .into_bytes()
    }

    fn answer(status: u16, body: Vec<u8>) -> Result<Answer, Unreached> {
        Ok(Answer {
            status,
            retry_after: None,
            body,
        })
    }

    fn issued(c: char, ttl: u64) -> Result<Answer, Unreached> {
        answer(200, issued_body(&fsk(c), ttl, 1))
    }

    fn refusal(status: u16, code: &str) -> Result<Answer, Unreached> {
        answer(
            status,
            format!(r#"{{"error":"{code}","message":"{SENTINEL_MESSAGE}"}}"#).into_bytes(),
        )
    }

    fn after(status: u16, code: &str, retry: Option<u64>) -> Result<Answer, Unreached> {
        Ok(Answer {
            status,
            retry_after: retry.map(Duration::from_secs),
            body: format!(r#"{{"error":"{code}","message":"{SENTINEL_MESSAGE}"}}"#).into_bytes(),
        })
    }

    #[derive(Clone)]
    struct Call {
        url: String,
        headers: Vec<(&'static str, String)>,
        body: Vec<u8>,
    }

    impl Call {
        fn header(&self, name: &str) -> &str {
            &self.headers.iter().find(|(n, _)| *n == name).unwrap().1
        }

        fn json(&self) -> serde_json::Value {
            serde_json::from_slice(&self.body).unwrap()
        }
    }

    #[derive(Default)]
    struct Stub {
        calls: Mutex<Vec<Call>>,
        answers: Mutex<VecDeque<Result<Answer, Unreached>>>,
    }

    impl Stub {
        fn answering(answers: Vec<Result<Answer, Unreached>>) -> Arc<Self> {
            let stub = Self::default();
            *stub.answers.lock().unwrap() = answers.into();
            Arc::new(stub)
        }

        fn queue(&self, answers: Vec<Result<Answer, Unreached>>) {
            self.answers.lock().unwrap().extend(answers);
        }

        fn calls(&self) -> Vec<Call> {
            self.calls.lock().unwrap().clone()
        }

        fn count(&self) -> usize {
            self.calls.lock().unwrap().len()
        }
    }

    impl Transport for Stub {
        fn post(
            &self,
            url: &str,
            headers: &[(&'static str, String)],
            body: &[u8],
        ) -> Result<Answer, Unreached> {
            self.calls.lock().unwrap().push(Call {
                url: url.to_owned(),
                headers: headers.to_vec(),
                body: body.to_vec(),
            });
            self.answers
                .lock()
                .unwrap()
                .pop_front()
                .expect("the stub has an answer queued for this call")
        }
    }

    fn cache(stub: &Arc<Stub>) -> (SessionKeys, Arc<FakeClock>) {
        let clock = Arc::new(FakeClock::new());
        let transport: Arc<dyn Transport> = stub.clone();
        let keys = SessionKeys::new(clock.clone(), transport, machine_keys());
        (keys, clock)
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn verifies(keys: &Keys, signature: &[u8], message: &[u8]) -> bool {
        let public = (0..keys.public_key().hex().len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&keys.public_key().hex()[i..i + 2], 16).unwrap())
            .collect::<Vec<u8>>();
        UnparsedPublicKey::new(&ED25519, public)
            .verify(message, signature)
            .is_ok()
    }

    const NONCE: &str = "AAECAwQFBgcICQoLDA0ODw";

    #[test]
    fn the_signed_bytes_are_the_recorded_vector() {
        let body = br#"{"session":"s-1"}"#;
        let bytes = signed_bytes(
            "post",
            "/base/v0/foundry/session-keys",
            1_766_000_000,
            NONCE,
            body,
        );
        let expected = "foundry-gateway-v1\nPOST\n/base/v0/foundry/session-keys\n1766000000\nAAECAwQFBgcICQoLDA0ODw\n9cbb78e3b67e67ce8bf502d5b10597a630ee00d310c8adc32a4f9b89981d83b3";
        assert_eq!(bytes, expected.as_bytes());
    }

    #[test]
    fn an_empty_body_hashes_the_empty_string() {
        let bytes = signed_bytes("get", "/p", 5, "n", b"");
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            "foundry-gateway-v1\nGET\n/p\n5\nn\ne3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn the_nonce_of_sixteen_counting_bytes_is_the_recorded_text() {
        let bytes: Vec<u8> = (0..16).collect();
        assert_eq!(encode_url(&bytes), NONCE);
    }

    #[test]
    fn the_path_keeps_what_the_gateway_url_carries_before_the_route() {
        assert_eq!(
            path_of("https://gw.example/base/v0/foundry/session-keys"),
            "/base/v0/foundry/session-keys"
        );
        assert_eq!(
            path_of("http://127.0.0.1:8317/v0/foundry/session-keys"),
            "/v0/foundry/session-keys"
        );
        assert_eq!(
            path_of("https://gw.example:8443/v0/foundry/session-keys/revoke?x=1#f"),
            "/v0/foundry/session-keys/revoke"
        );
    }

    #[test]
    fn a_request_goes_to_the_gateway_url_with_its_trailing_slash_trimmed() {
        let stub = Stub::answering(vec![issued('a', 3000), issued('b', 3000)]);
        let keys = machine_keys();
        issue(&*stub, &keys, "https://gw.example/base/", "s-1", None).unwrap();
        issue(&*stub, &keys, "http://127.0.0.1:8317", "s-1", None).unwrap();
        let calls = stub.calls();
        assert_eq!(
            calls[0].url,
            "https://gw.example/base/v0/foundry/session-keys"
        );
        assert_eq!(
            calls[1].url,
            "http://127.0.0.1:8317/v0/foundry/session-keys"
        );
    }

    #[test]
    fn a_signed_request_carries_four_headers_that_verify() {
        let keys = machine_keys();
        let body = br#"{"session":"s-1"}"#;
        let nonce: [u8; 16] = std::array::from_fn(|i| i as u8);
        let signed = sign_at(
            &keys,
            "post",
            "/v0/foundry/session-keys",
            body,
            1_766_000_000,
            nonce,
        );
        let headers = signed.headers();
        let names: Vec<_> = headers.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            names,
            [
                "Foundry-Machine",
                "Foundry-Time",
                "Foundry-Nonce",
                "Foundry-Signature"
            ]
        );
        let value = |name: &str| headers.iter().find(|(n, _)| *n == name).unwrap().1.clone();
        assert_eq!(value("Foundry-Machine"), keys.me().to_string());
        assert_eq!(value("Foundry-Time"), "1766000000");
        assert_eq!(value("Foundry-Nonce"), NONCE);
        let signature = crate::base64::decode(&value("Foundry-Signature"))
            .or_else(|| {
                let mut padded = value("Foundry-Signature");
                while padded.len() % 4 != 0 {
                    padded.push('=');
                }
                crate::base64::decode(&padded.replace('-', "+").replace('_', "/"))
            })
            .unwrap();
        assert_eq!(signature.len(), 64);
        assert!(!value("Foundry-Signature").contains('='));
        let message = signed_bytes(
            "post",
            "/v0/foundry/session-keys",
            1_766_000_000,
            NONCE,
            body,
        );
        assert!(verifies(&keys, &signature, &message));
        let other = String::from_utf8(message).unwrap().replacen(
            "foundry-gateway-v1",
            "foundry link proof",
            1,
        );
        assert!(!verifies(&keys, &signature, other.as_bytes()));
    }

    #[test]
    fn a_signature_does_not_verify_over_another_body() {
        let keys = machine_keys();
        let signed = sign_at(&keys, "POST", "/p", b"one", 7, [0; 16]);
        let headers = signed.headers();
        let value = headers
            .iter()
            .find(|(n, _)| *n == "Foundry-Signature")
            .unwrap()
            .1
            .clone();
        let mut padded = value.replace('-', "+").replace('_', "/");
        while padded.len() % 4 != 0 {
            padded.push('=');
        }
        let signature = crate::base64::decode(&padded).unwrap();
        assert!(verifies(
            &keys,
            &signature,
            &signed_bytes("POST", "/p", 7, &encode_url(&[0; 16]), b"one")
        ));
        assert!(!verifies(
            &keys,
            &signature,
            &signed_bytes("POST", "/p", 7, &encode_url(&[0; 16]), b"two")
        ));
    }

    #[test]
    fn sign_draws_a_fresh_nonce_of_twenty_two_characters() {
        let keys = machine_keys();
        let one = sign(&keys, "POST", "/p", b"");
        let two = sign(&keys, "POST", "/p", b"");
        let nonce = |signed: &Signed| {
            signed
                .headers()
                .iter()
                .find(|(n, _)| *n == "Foundry-Nonce")
                .unwrap()
                .1
                .clone()
        };
        assert_eq!(nonce(&one).len(), 22);
        assert_ne!(nonce(&one), nonce(&two));
        let time: u64 = one
            .headers()
            .iter()
            .find(|(n, _)| *n == "Foundry-Time")
            .unwrap()
            .1
            .parse()
            .unwrap();
        assert!(time > 1_700_000_000);
    }

    #[test]
    fn issue_sends_the_route_the_body_and_the_four_headers() {
        let stub = Stub::answering(vec![issued('a', 3000), issued('b', 3600)]);
        let keys = machine_keys();
        issue(&*stub, &keys, GATEWAY, "s-1", None).unwrap();
        issue(&*stub, &keys, GATEWAY, "s-1", Some(3600)).unwrap();
        let calls = stub.calls();
        assert_eq!(calls[0].url, "https://gw.example/v0/foundry/session-keys");
        assert_eq!(calls[0].body, br#"{"session":"s-1"}"#);
        assert_eq!(
            calls[1].body,
            br#"{"session":"s-1","min_ttl_seconds":3600}"#
        );
        for call in &calls {
            for name in [
                "Foundry-Machine",
                "Foundry-Time",
                "Foundry-Nonce",
                "Foundry-Signature",
            ] {
                assert!(!call.header(name).is_empty(), "{name}");
            }
            assert_eq!(call.header("Foundry-Machine"), keys.me().to_string());
        }
    }

    #[test]
    fn the_signature_of_a_call_covers_the_path_and_the_body_it_sent() {
        let stub = Stub::answering(vec![issued('a', 3000)]);
        let keys = machine_keys();
        issue(&*stub, &keys, "https://gw.example/base", "s-1", None).unwrap();
        let call = &stub.calls()[0];
        let time: u64 = call.header("Foundry-Time").parse().unwrap();
        let message = signed_bytes(
            "POST",
            "/base/v0/foundry/session-keys",
            time,
            call.header("Foundry-Nonce"),
            &call.body,
        );
        let mut padded = call
            .header("Foundry-Signature")
            .replace('-', "+")
            .replace('_', "/");
        while padded.len() % 4 != 0 {
            padded.push('=');
        }
        let signature = crate::base64::decode(&padded).unwrap();
        assert!(verifies(&keys, &signature, &message));
    }

    #[test]
    fn a_200_maps_to_the_key_its_lifetime_and_its_epoch() {
        let stub = Stub::answering(vec![answer(200, issued_body(&fsk('k'), 2400, 7))]);
        let got = issue(&*stub, &machine_keys(), GATEWAY, "s-1", None).unwrap();
        assert_eq!(got.key.expose(), fsk('k'));
        assert_eq!(got.ttl_seconds, 2400);
        assert_eq!(got.epoch, 7);
    }

    fn refused_by(answer: Result<Answer, Unreached>, min_ttl: Option<u64>) -> Refused {
        let stub = Stub::answering(vec![answer]);
        issue(&*stub, &machine_keys(), GATEWAY, "s-1", min_ttl).unwrap_err()
    }

    #[test]
    fn every_answer_of_the_contract_maps_to_its_refusal() {
        let cases = [
            (refusal(401, "bad-signature"), Refusal::BadSignature),
            (refusal(401, "stale-request"), Refusal::StaleRequest),
            (refusal(401, "nonce-reused"), Refusal::NonceReused),
            (refusal(403, "not-enrolled"), Refusal::NotEnrolled),
            (refusal(403, "revoked"), Refusal::Revoked),
            (refusal(429, "rate-limited"), Refusal::RateLimited),
            (refusal(503, "unavailable"), Refusal::Unavailable),
            (
                refusal(401, "something-new"),
                Refusal::Failed { status: Some(401) },
            ),
            (
                refusal(403, "something-new"),
                Refusal::Failed { status: Some(403) },
            ),
            (
                refusal(500, "bad-signature"),
                Refusal::Failed { status: Some(500) },
            ),
            (refusal(404, "nope"), Refusal::Failed { status: Some(404) }),
            (
                answer(500, b"<html>".to_vec()),
                Refusal::Failed { status: Some(500) },
            ),
            (
                answer(401, b"".to_vec()),
                Refusal::Failed { status: Some(401) },
            ),
            (answer(429, b"".to_vec()), Refusal::RateLimited),
            (answer(503, b"".to_vec()), Refusal::Unavailable),
            (Err(Unreached::TimedOut), Refusal::TimedOut),
            (Err(Unreached::Failed), Refusal::Failed { status: None }),
        ];
        for (given, expected) in cases {
            let refused = refused_by(given, None);
            assert_eq!(refused.why, expected);
        }
    }

    #[test]
    fn a_retry_after_rides_on_any_refusal() {
        let refused = refused_by(after(429, "rate-limited", Some(60)), None);
        assert_eq!(refused.why, Refusal::RateLimited);
        assert_eq!(refused.retry_after, Some(secs(60)));
        let refused = refused_by(after(500, "x", Some(5)), None);
        assert_eq!(refused.retry_after, Some(secs(5)));
        assert_eq!(refused_by(refusal(503, "x"), None).retry_after, None);
    }

    #[test]
    fn a_lifetime_outside_the_range_is_a_failed_issue() {
        for ttl in [1799, 3601, 0] {
            let refused = refused_by(answer(200, issued_body(&fsk('a'), ttl, 1)), None);
            assert_eq!(refused.why, Refusal::Failed { status: Some(200) }, "{ttl}");
        }
        for ttl in [1800, 3600] {
            let stub = Stub::answering(vec![answer(200, issued_body(&fsk('a'), ttl, 1))]);
            assert!(issue(&*stub, &machine_keys(), GATEWAY, "s", None).is_ok());
        }
    }

    #[test]
    fn a_lifetime_under_the_minimum_asked_is_a_failed_issue() {
        let refused = refused_by(answer(200, issued_body(&fsk('a'), 3000, 1)), Some(3600));
        assert_eq!(refused.why, Refusal::Failed { status: Some(200) });
        let stub = Stub::answering(vec![answer(200, issued_body(&fsk('a'), 3600, 1))]);
        assert!(issue(&*stub, &machine_keys(), GATEWAY, "s", Some(3600)).is_ok());
    }

    #[test]
    fn a_200_with_a_bad_key_or_body_is_a_failed_issue() {
        let bad_keys = [
            "sk-not-this-form".to_owned(),
            format!("fsk_{}", "a".repeat(42)),
            format!("xfsk_{}", "a".repeat(43)),
            format!("fsk_{}!", "a".repeat(43)),
            String::new(),
        ];
        for key in bad_keys {
            let refused = refused_by(answer(200, issued_body(&key, 3000, 1)), None);
            assert_eq!(refused.why, Refusal::Failed { status: Some(200) }, "{key}");
        }
        for body in [&b"not json"[..], b"{}", br#"{"key":"x"}"#, b""] {
            let refused = refused_by(answer(200, body.to_vec()), None);
            assert_eq!(refused.why, Refusal::Failed { status: Some(200) });
        }
    }

    #[test]
    fn a_longer_key_is_accepted_and_any_other_2xx_is_a_failed_issue() {
        let long = format!("fsk_{}", "aB_-".repeat(20));
        let stub = Stub::answering(vec![answer(200, issued_body(&long, 3000, 1))]);
        assert!(issue(&*stub, &machine_keys(), GATEWAY, "s", None).is_ok());
        let refused = refused_by(answer(201, issued_body(&fsk('a'), 3000, 1)), None);
        assert_eq!(refused.why, Refusal::Failed { status: Some(201) });
        let refused = refused_by(answer(204, Vec::new()), None);
        assert_eq!(refused.why, Refusal::Failed { status: Some(204) });
    }

    #[test]
    fn revoke_session_sends_its_route_and_takes_204() {
        let stub = Stub::answering(vec![answer(204, Vec::new())]);
        let keys = machine_keys();
        revoke_session(&*stub, &keys, "https://gw.example/", "s-1").unwrap();
        let call = &stub.calls()[0];
        assert_eq!(
            call.url,
            "https://gw.example/v0/foundry/session-keys/revoke"
        );
        assert_eq!(call.body, br#"{"session":"s-1"}"#);
        assert_eq!(call.header("Foundry-Machine"), keys.me().to_string());
    }

    #[test]
    fn revoke_session_reads_anything_but_204_as_a_failure() {
        for (given, expected) in [
            (
                answer(500, Vec::new()),
                Refusal::Failed { status: Some(500) },
            ),
            (
                answer(200, Vec::new()),
                Refusal::Failed { status: Some(200) },
            ),
            (
                answer(202, Vec::new()),
                Refusal::Failed { status: Some(202) },
            ),
            (refusal(403, "revoked"), Refusal::Revoked),
            (Err(Unreached::TimedOut), Refusal::TimedOut),
            (Err(Unreached::Failed), Refusal::Failed { status: None }),
        ] {
            let stub = Stub::answering(vec![given]);
            let refused = revoke_session(&*stub, &machine_keys(), GATEWAY, "s").unwrap_err();
            assert_eq!(refused.why, expected);
        }
    }

    #[test]
    fn a_key_with_more_than_900_seconds_left_is_answered_as_held() {
        let stub = Stub::answering(vec![issued('a', 1800)]);
        let (keys, clock) = cache(&stub);
        let first = keys.start(GATEWAY, "s-1", None).unwrap();
        assert_eq!(first.expose(), fsk('a'));
        clock.advance(secs(899));
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('a'));
        assert_eq!(stub.count(), 1);
    }

    #[test]
    fn a_key_with_900_seconds_left_or_fewer_is_renewed() {
        let stub = Stub::answering(vec![
            issued('a', 1800),
            issued('b', 1800),
            issued('c', 1800),
        ]);
        let (keys, clock) = cache(&stub);
        keys.start(GATEWAY, "s-1", None).unwrap();
        clock.advance(secs(900));
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('b'));
        assert_eq!(stub.count(), 2);
        clock.advance(secs(899));
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('b'));
        clock.advance(secs(2));
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('c'));
        assert_eq!(stub.count(), 3);
        assert!(
            stub.calls()
                .iter()
                .all(|c| c.json() == serde_json::json!({"session": "s-1"}))
        );
    }

    #[test]
    fn the_deadline_is_the_clock_at_arrival_plus_the_lifetime() {
        let stub = Stub::answering(vec![issued('a', 3600), issued('b', 3600)]);
        let (keys, clock) = cache(&stub);
        clock.advance(secs(10_000));
        keys.start(GATEWAY, "s-1", None).unwrap();
        clock.advance(secs(2699));
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('a'));
        clock.advance(secs(2));
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('b'));
    }

    #[test]
    fn a_renewal_that_fails_while_the_held_key_is_valid_answers_the_held_key() {
        let stub = Stub::answering(vec![issued('a', 1800), refusal(503, "unavailable")]);
        let (keys, clock) = cache(&stub);
        keys.start(GATEWAY, "s-1", None).unwrap();
        clock.advance(secs(1000));
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('a'));
        assert_eq!(stub.count(), 2);
    }

    #[test]
    fn a_renewal_that_fails_with_no_valid_key_answers_no_valid_key() {
        let stub = Stub::answering(vec![issued('a', 1800), refusal(503, "unavailable")]);
        let (keys, clock) = cache(&stub);
        keys.start(GATEWAY, "s-1", None).unwrap();
        clock.advance(secs(1800));
        assert!(keys.key(GATEWAY, "s-1").is_err());
        assert_eq!(NoValidKey.to_string(), "no valid session key is held");
    }

    #[test]
    fn a_session_that_holds_nothing_is_issued_a_key_on_request() {
        let stub = Stub::answering(vec![issued('a', 3000)]);
        let (keys, _) = cache(&stub);
        assert_eq!(keys.key(GATEWAY, "adopted").unwrap().expose(), fsk('a'));
        assert_eq!(stub.count(), 1);
        assert_eq!(keys.key(GATEWAY, "adopted").unwrap().expose(), fsk('a'));
        assert_eq!(stub.count(), 1);
    }

    #[test]
    fn a_session_that_holds_nothing_and_is_refused_gets_no_valid_key() {
        let stub = Stub::answering(vec![refusal(503, "unavailable")]);
        let (keys, _) = cache(&stub);
        assert!(keys.key(GATEWAY, "adopted").is_err());
    }

    #[test]
    fn a_429_with_retry_after_holds_off_the_issuer_for_that_long() {
        let stub = Stub::answering(vec![
            issued('a', 1800),
            after(429, "rate-limited", Some(60)),
        ]);
        let (keys, clock) = cache(&stub);
        keys.start(GATEWAY, "s-1", None).unwrap();
        clock.advance(secs(1000));
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('a'));
        assert_eq!(stub.count(), 2);
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('a'));
        clock.advance(secs(59));
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('a'));
        assert_eq!(stub.count(), 2);
        stub.queue(vec![issued('b', 1800)]);
        clock.advance(secs(1));
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('b'));
        assert_eq!(stub.count(), 3);
    }

    #[test]
    fn a_503_with_no_retry_after_holds_off_for_thirty_seconds() {
        let stub = Stub::answering(vec![refusal(503, "unavailable")]);
        let (keys, clock) = cache(&stub);
        assert!(keys.key(GATEWAY, "s-1").is_err());
        assert_eq!(stub.count(), 1);
        assert!(keys.key(GATEWAY, "s-1").is_err());
        clock.advance(secs(29));
        assert!(keys.key(GATEWAY, "s-1").is_err());
        assert_eq!(stub.count(), 1);
        stub.queue(vec![issued('a', 3000)]);
        clock.advance(secs(1));
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('a'));
        assert_eq!(stub.count(), 2);
    }

    #[test]
    fn a_timeout_and_a_failed_issue_begin_a_back_off_too() {
        for first in [
            Err(Unreached::TimedOut),
            Err(Unreached::Failed),
            answer(200, b"x".to_vec()),
        ] {
            let stub = Stub::answering(vec![first]);
            let (keys, clock) = cache(&stub);
            assert!(keys.key(GATEWAY, "s-1").is_err());
            clock.advance(secs(29));
            assert!(keys.key(GATEWAY, "s-1").is_err());
            assert_eq!(stub.count(), 1);
        }
    }

    #[test]
    fn a_start_during_back_off_gets_the_refusal_that_began_it() {
        let stub = Stub::answering(vec![refusal(403, "revoked")]);
        let (keys, clock) = cache(&stub);
        let first = keys.start(GATEWAY, "s-1", None).unwrap_err();
        assert_eq!(first.why, Refusal::Revoked);
        let again = keys.start(GATEWAY, "s-2", Some(3600)).unwrap_err();
        assert_eq!(again.why, Refusal::Revoked);
        assert_eq!(stub.count(), 1);
        clock.advance(secs(30));
        stub.queue(vec![issued('a', 3000)]);
        assert!(keys.start(GATEWAY, "s-2", None).is_ok());
        assert_eq!(stub.count(), 2);
    }

    #[test]
    fn a_start_begins_a_back_off_on_a_refusal_with_its_retry_after() {
        let stub = Stub::answering(vec![after(429, "rate-limited", Some(90))]);
        let (keys, clock) = cache(&stub);
        keys.start(GATEWAY, "s-1", None).unwrap_err();
        clock.advance(secs(89));
        let again = keys.start(GATEWAY, "s-1", None).unwrap_err();
        assert_eq!(again.why, Refusal::RateLimited);
        assert_eq!(again.retry_after, Some(secs(90)));
        assert_eq!(stub.count(), 1);
    }

    #[test]
    fn a_back_off_on_one_gateway_does_not_block_another() {
        let stub = Stub::answering(vec![refusal(503, "unavailable"), issued('a', 3000)]);
        let (keys, _) = cache(&stub);
        assert!(keys.key(GATEWAY, "s-1").is_err());
        assert_eq!(
            keys.start("https://other.example", "s-2", None)
                .unwrap()
                .expose(),
            fsk('a')
        );
        assert_eq!(stub.count(), 2);
        assert!(keys.start(GATEWAY, "s-3", None).is_err());
        assert_eq!(stub.count(), 2);
    }

    #[test]
    fn end_sends_one_revoke_to_the_gateway_the_key_came_from_and_drops_the_key() {
        let stub = Stub::answering(vec![
            issued('a', 3000),
            answer(204, Vec::new()),
            issued('b', 3000),
        ]);
        let (keys, _) = cache(&stub);
        keys.start("https://gw.example/base", "s-1", None).unwrap();
        keys.end("s-1");
        let calls = stub.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(
            calls[1].url,
            "https://gw.example/base/v0/foundry/session-keys/revoke"
        );
        assert_eq!(calls[1].body, br#"{"session":"s-1"}"#);
        assert_eq!(
            keys.key("https://gw.example/base", "s-1").unwrap().expose(),
            fsk('b')
        );
        assert_eq!(stub.count(), 3);
    }

    #[test]
    fn end_of_a_session_that_holds_nothing_sends_nothing() {
        let stub = Stub::answering(vec![]);
        let (keys, _) = cache(&stub);
        keys.end("s-1");
        assert_eq!(stub.count(), 0);
    }

    #[test]
    fn a_failing_revoke_is_logged_with_its_status_and_not_retried() {
        let stub = Stub::answering(vec![issued('a', 3000), answer(500, Vec::new())]);
        let (keys, _) = cache(&stub);
        keys.start(GATEWAY, "s-1", None).unwrap();
        let logged = Logged::default();
        let _guard = logged.capture();
        keys.end("s-1");
        assert_eq!(stub.count(), 2);
        assert!(logged.text().contains("500"), "{}", logged.text());
        keys.end("s-1");
        assert_eq!(stub.count(), 2);
    }

    #[test]
    fn across_a_whole_life_only_the_two_routes_are_called_with_only_their_fields() {
        let stub = Stub::answering(vec![
            issued('a', 1800),
            issued('b', 1800),
            answer(204, Vec::new()),
        ]);
        let (keys, clock) = cache(&stub);
        keys.start(GATEWAY, "s-1", Some(1800)).unwrap();
        keys.key(GATEWAY, "s-1").unwrap();
        clock.advance(secs(1000));
        keys.key(GATEWAY, "s-1").unwrap();
        keys.end("s-1");
        let calls = stub.calls();
        assert_eq!(calls.len(), 3);
        for call in &calls {
            assert!(
                call.url == "https://gw.example/v0/foundry/session-keys"
                    || call.url == "https://gw.example/v0/foundry/session-keys/revoke",
                "{}",
                call.url
            );
            let body = call.json();
            for name in body.as_object().unwrap().keys() {
                assert!(name == "session" || name == "min_ttl_seconds", "{name}");
            }
            assert_eq!(body["session"], "s-1");
        }
        assert_eq!(calls[0].json()["min_ttl_seconds"], 1800);
        assert!(calls[1].json().get("min_ttl_seconds").is_none());
    }

    #[test]
    fn nothing_the_issuer_sent_or_the_machine_signed_reaches_a_log_or_a_display() {
        let key = fsk('Z');
        let stub = Stub::answering(vec![
            answer(200, issued_body(&key, 1800, 1)),
            after(429, "rate-limited", Some(60)),
            answer(
                500,
                format!(r#"{{"error":"x","message":"{SENTINEL_MESSAGE} {key}"}}"#).into_bytes(),
            ),
            refusal(403, "revoked"),
            answer(
                500,
                format!(r#"{{"message":"{SENTINEL_MESSAGE}"}}"#).into_bytes(),
            ),
        ]);
        let logged = Logged::default();
        let _guard = logged.capture();
        let (held, clock) = cache(&stub);
        let first = held.start(GATEWAY, "s-1", None).unwrap();
        clock.advance(secs(1000));
        held.key(GATEWAY, "s-1").unwrap();
        clock.advance(secs(61));
        held.key(GATEWAY, "s-1").unwrap();
        clock.advance(secs(61));
        held.key(GATEWAY, "s-1").unwrap();
        held.end("s-1");
        let other = machine_keys();
        let signed = sign(&other, "POST", "/p", b"{}");
        let signature = signed
            .headers()
            .iter()
            .find(|(n, _)| *n == "Foundry-Signature")
            .unwrap()
            .1
            .clone();
        let nonce = signed
            .headers()
            .iter()
            .find(|(n, _)| *n == "Foundry-Nonce")
            .unwrap()
            .1
            .clone();
        let refusals = [
            Refusal::BadSignature,
            Refusal::StaleRequest,
            Refusal::NonceReused,
            Refusal::NotEnrolled,
            Refusal::Revoked,
            Refusal::RateLimited,
            Refusal::Unavailable,
            Refusal::TimedOut,
            Refusal::Failed { status: Some(500) },
            Refusal::Failed { status: None },
        ];
        let mut shown = String::new();
        for why in refusals {
            let refused = Refused {
                why: why.clone(),
                retry_after: Some(secs(3)),
            };
            shown.push_str(&format!("{why} {why:?} {refused} {refused:?}\n"));
        }
        shown.push_str(&format!("{NoValidKey} {NoValidKey:?}\n"));
        let issued = Issued {
            key: first.clone(),
            ttl_seconds: 1800,
            epoch: 1,
        };
        shown.push_str(&format!("{issued:?} {first:?} {signed:?}\n"));
        shown.push_str(&logged.text());
        for secret in [
            key.as_str(),
            &key[4..],
            SENTINEL_MESSAGE,
            nonce.as_str(),
            signature.as_str(),
        ] {
            assert!(!shown.contains(secret), "{secret} in {shown}");
        }
        assert!(!logged.text().is_empty());
    }

    #[test]
    fn a_refusal_names_only_its_code_or_status() {
        let refused = Refused {
            why: Refusal::BadSignature,
            retry_after: None,
        };
        assert_eq!(
            refused.to_string(),
            "the issuer refused the signature (bad-signature)"
        );
        let refused = Refused {
            why: Refusal::Failed { status: Some(500) },
            retry_after: None,
        };
        assert_eq!(refused.to_string(), "the issuer answered 500");
    }

    #[test]
    fn the_enroll_line_is_the_machine_id_and_its_public_key() {
        let keys = machine_keys();
        let line = enroll_line(&keys);
        let (me, hex) = line.split_once(' ').unwrap();
        assert_eq!(me, keys.me().to_string());
        assert_eq!(hex, keys.public_key().hex());
        assert_eq!(hex.len(), 64);
        assert!(
            hex.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        assert!(!line.contains('\n'));
    }

    fn serve_once(reply: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(secs(5))).unwrap();
            let mut seen = Vec::new();
            let mut buf = [0_u8; 1024];
            while !String::from_utf8_lossy(&seen).contains("\r\n\r\n{") {
                match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => seen.extend_from_slice(&buf[..n]),
                }
            }
            stream.write_all(reply.as_bytes()).unwrap();
            String::from_utf8_lossy(&seen).into_owned()
        });
        (url, handle)
    }

    #[test]
    fn the_http_transport_sends_the_headers_and_reads_status_retry_after_and_body() {
        let (url, handle) = serve_once(
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 60\r\nContent-Length: 9\r\nConnection: close\r\n\r\n{\"a\":\"b\"}",
        );
        let got = Http
            .post(
                &format!("{url}/v0/foundry/session-keys"),
                &[
                    ("Foundry-Machine", "m-1".to_owned()),
                    ("Foundry-Nonce", "n-1".to_owned()),
                ],
                b"{\"session\":\"s\"}",
            )
            .unwrap();
        assert_eq!(got.status, 429);
        assert_eq!(got.retry_after, Some(secs(60)));
        assert_eq!(got.body, b"{\"a\":\"b\"}");
        let request = handle.join().unwrap().to_ascii_lowercase();
        assert!(
            request.starts_with("post /v0/foundry/session-keys http/1.1"),
            "{request}"
        );
        assert!(request.contains("foundry-machine: m-1"));
        assert!(request.contains("foundry-nonce: n-1"));
        assert!(request.contains("content-type: application/json"));
    }

    #[test]
    fn the_http_transport_reads_a_retry_after_that_is_not_seconds_as_none() {
        let (url, handle) = serve_once(
            "HTTP/1.1 503 Service Unavailable\r\nRetry-After: Wed, 21 Oct 2026 07:28:00 GMT\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        let got = Http.post(&format!("{url}/x"), &[], b"{}").unwrap();
        assert_eq!(got.status, 503);
        assert_eq!(got.retry_after, None);
        handle.join().unwrap();
    }

    #[test]
    fn the_http_transport_reports_a_refused_connection_as_failed() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let got = Http.post(&format!("http://127.0.0.1:{port}/x"), &[], b"{}");
        assert!(matches!(got, Err(Unreached::Failed)));
    }
}
