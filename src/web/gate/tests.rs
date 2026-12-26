use super::*;
use crate::testing::Bench;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};

const NOW: i64 = 1_798_023_600;
const HOST: &str = "axiom.example.org";
/// The secret of RFC 6238, appendix B.
const RFC: &[u8] = b"12345678901234567890";

fn gate(b: &Bench) -> Gate {
    Gate::new(
        Secret {
            host: HOST.to_owned(),
            days: 7,
            code: keys::to_base32(RFC),
        },
        b.dir.path().join("state.json"),
    )
    .unwrap()
}

fn ask(method: &str, path: &str, more: &str, body: &Value) -> Ask {
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: x\r\nRemote-User: anna\r\nOrigin: https://{HOST}{more}"
    );
    Ask::parse(&head, body.to_string().as_bytes()).unwrap()
}

fn post(gate: &mut Gate, path: &str, cookie: &str, body: &Value, now: i64) -> Answer {
    let ask = ask("POST", path, &format!("\r\nCookie: a=b; {cookie}"), body);
    gate.answer(&ask, now).unwrap()
}

fn passes(gate: &mut Gate, cookie: &str, user: &str, now: i64) -> bool {
    let head = format!("GET /check HTTP/1.1\r\nRemote-User: {user}\r\nCookie: {cookie}");
    let answer = gate.answer(&Ask::parse(&head, b"").unwrap(), now).unwrap();
    assert!(answer.status == 204 || answer.header("Location") == "/gate/");
    answer.status == 204
}

fn enter(gate: &mut Gate, now: i64) -> String {
    let code = keys::code(RFC, now / 30);
    let answer = post(gate, "/gate/code", "", &json!({"code": code}), now);
    assert_eq!(answer.status, 204);
    let cookie = answer.header("Set-Cookie");
    assert!(cookie.ends_with("; Path=/; Max-Age=604800; Secure; HttpOnly; SameSite=Strict"));
    cookie.split(';').next().unwrap().to_owned()
}

#[test]
fn codes_are_those_of_the_standard() {
    for (time, code) in [
        (59, "287082"),
        (1_111_111_109, "081804"),
        (20_000_000_000, "353130"),
    ] {
        assert_eq!(keys::code(RFC, time / 30), code);
    }
    assert_eq!(keys::to_base32(RFC), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
    for len in 0..40_u8 {
        let data: Vec<u8> = (0..len).map(|i| i.wrapping_mul(37)).collect();
        assert_eq!(keys::from_base64(&keys::to_base64(&data)).unwrap(), data);
        assert_eq!(keys::from_base32(&keys::to_base32(&data)).unwrap(), data);
    }
    assert_eq!(keys::from_base64("a+b"), None);
}

#[test]
fn a_code_opens_for_seven_days_and_not_longer() {
    let b = Bench::new();
    let mut gate = gate(&b);
    assert!(!passes(&mut gate, "", "anna", NOW));
    let cookie = enter(&mut gate, NOW);
    assert!(passes(&mut gate, &cookie, "anna", NOW + 7 * DAY - 1));
    // Using the page does not make it longer.
    assert!(!passes(&mut gate, &cookie, "anna", NOW + 7 * DAY));
    // Another account cannot use the cookie, and nobody without a name.
    assert!(!passes(&mut gate, &cookie, "ben", NOW));
    let nameless = Ask::parse(&format!("GET /check HTTP/1.1\r\nCookie: {cookie}"), b"").unwrap();
    assert_eq!(gate.answer(&nameless, NOW).unwrap().status, 403);
}

#[test]
fn a_restart_keeps_the_sessions_and_a_new_secret_ends_them() {
    let b = Bench::new();
    let cookie = enter(&mut gate(&b), NOW);
    let mut again = gate(&b);
    assert!(passes(&mut again, &cookie, "anna", NOW + 1));
    // The file does not hold the cookie itself.
    let text = b.read("state.json");
    assert!(!text.contains(cookie.split('=').nth(1).unwrap()));
    let mut other = Gate::new(
        Secret {
            code: keys::to_base32(b"another secret of 20"),
            ..again.secret.clone()
        },
        b.dir.path().join("state.json"),
    )
    .unwrap();
    assert!(!passes(&mut other, &cookie, "anna", NOW + 1));
}

#[test]
fn a_code_works_once_and_guessing_gets_slower() {
    let b = Bench::new();
    let mut gate = gate(&b);
    enter(&mut gate, NOW);
    let code = json!({"code": keys::code(RFC, NOW / 30)});
    assert_eq!(post(&mut gate, "/gate/code", "", &code, NOW).status, 403);
    for _ in 1..5 {
        post(&mut gate, "/gate/code", "", &json!({"code": "1"}), NOW);
    }
    // Now even the right code has to wait, also after a restart.
    let next = NOW + 29;
    let right = json!({"code": keys::code(RFC, next / 30 + 1)});
    let mut gate = super::tests::gate(&b);
    assert_eq!(post(&mut gate, "/gate/code", "", &right, next).status, 429);
    assert_eq!(
        post(&mut gate, "/gate/code", "", &right, NOW + 30).status,
        204
    );
}

#[test]
fn another_site_cannot_send_anything() {
    let b = Bench::new();
    let mut gate = gate(&b);
    let body = json!({"code": keys::code(RFC, NOW / 30)}).to_string();
    for origin in [
        "",
        "Origin: https://evil.example.org\r\n",
        "Origin: null\r\n",
    ] {
        let head = format!("POST /gate/code HTTP/1.1\r\n{origin}Remote-User: anna");
        let ask = Ask::parse(&head, body.as_bytes()).unwrap();
        assert_eq!(gate.answer(&ask, NOW).unwrap().status, 403);
    }
}

/// What a browser with a passkey sends.
struct Device {
    pair: EcdsaKeyPair,
}

impl Device {
    fn new() -> Self {
        let rng = SystemRandom::new();
        let alg = &ECDSA_P256_SHA256_ASN1_SIGNING;
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(alg, &rng).unwrap();
        Self {
            pair: EcdsaKeyPair::from_pkcs8(alg, pkcs8.as_ref(), &rng).unwrap(),
        }
    }

    fn client(gate: &mut Gate, kind: &str, origin: &str) -> Vec<u8> {
        let answer = post(gate, "/gate/challenge", "", &json!({}), NOW);
        let asked: Value = serde_json::from_slice(&answer.body).unwrap();
        json!({"type": kind, "challenge": asked["challenge"], "origin": origin})
            .to_string()
            .into_bytes()
    }

    fn register(&self, gate: &mut Gate, cookie: &str, now: i64) -> u16 {
        let client = Self::client(gate, "webauthn.create", &format!("https://{HOST}"));
        let mut key = vec![
            0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06,
            0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
        ];
        key.extend_from_slice(self.pair.public_key().as_ref());
        let body =
            json!({"id": "a2V5", "key": keys::to_base64(&key), "client": keys::to_base64(&client)});
        post(gate, "/gate/register", cookie, &body, now).status
    }

    fn sign(&self, client: &[u8], host: &str, flags: u8) -> Value {
        let sha = |d: &[u8]| ring::digest::digest(&ring::digest::SHA256, d);
        let mut auth = sha(host.as_bytes()).as_ref().to_vec();
        auth.extend_from_slice(&[flags, 0, 0, 0, 0]);
        let mut text = auth.clone();
        text.extend_from_slice(sha(client).as_ref());
        let signature = self.pair.sign(&SystemRandom::new(), &text).unwrap();
        json!({
            "id": "a2V5", "client": keys::to_base64(client), "auth": keys::to_base64(&auth),
            "signature": keys::to_base64(signature.as_ref()),
        })
    }
}

#[test]
fn a_passkey_opens_only_with_a_fresh_question_of_this_page() {
    let b = Bench::new();
    let mut gate = gate(&b);
    let device = Device::new();
    // Only shortly after unlocking a new one can be added.
    assert_eq!(device.register(&mut gate, "", NOW), 403);
    let cookie = enter(&mut gate, NOW);
    assert_eq!(device.register(&mut gate, &cookie, NOW + FRESH), 403);
    assert_eq!(device.register(&mut gate, &cookie, NOW), 204);

    let page = format!("https://{HOST}");
    let mut attempt = |device: &Device, origin: &str, host: &str, flags: u8, twice: bool| {
        let client = Device::client(&mut gate, "webauthn.get", origin);
        let body = device.sign(&client, host, flags);
        if twice {
            post(&mut gate, "/gate/passkey", "", &body, NOW);
        }
        post(&mut gate, "/gate/passkey", "", &body, NOW).status
    };
    assert_eq!(attempt(&device, &page, HOST, 5, false), 204);
    assert_eq!(attempt(&device, &page, HOST, 5, true), 403);
    assert_eq!(
        attempt(&device, "https://evil.example.org", HOST, 5, false),
        403
    );
    assert_eq!(attempt(&device, &page, "evil.example.org", 5, false), 403);
    // Touched, but the person was not checked.
    assert_eq!(attempt(&device, &page, HOST, 1, false), 403);
    assert_eq!(attempt(&Device::new(), &page, HOST, 5, false), 403);
}

#[test]
fn one_passkey_is_deleted_with_the_browsers_it_opened() {
    let b = Bench::new();
    let mut gate = gate(&b);
    let device = Device::new();
    let laptop = enter(&mut gate, NOW);
    assert_eq!(device.register(&mut gate, &laptop, NOW), 204);
    let client = Device::client(&mut gate, "webauthn.get", &format!("https://{HOST}"));
    let body = device.sign(&client, HOST, 5);
    let opened = post(&mut gate, "/gate/passkey", "", &body, NOW);
    let phone = opened.header("Set-Cookie").split(';').next().unwrap();
    let id = json!({"id": "a2V5"});
    assert_eq!(post(&mut gate, "/gate/forget", "", &id, NOW).status, 403);
    assert_eq!(
        post(&mut gate, "/gate/forget", &laptop, &id, NOW).status,
        204
    );
    assert_eq!(
        post(&mut gate, "/gate/forget", &laptop, &id, NOW).status,
        404
    );
    assert!(!passes(&mut gate, phone, "anna", NOW));
    assert!(passes(&mut gate, &laptop, "anna", NOW));
    let client = Device::client(&mut gate, "webauthn.get", &format!("https://{HOST}"));
    let body = device.sign(&client, HOST, 5);
    assert_eq!(post(&mut gate, "/gate/passkey", "", &body, NOW).status, 403);
}

#[test]
fn locking_ends_only_this_browser() {
    let b = Bench::new();
    let mut gate = gate(&b);
    let (one, two) = (enter(&mut gate, NOW), enter(&mut gate, NOW + 30));
    assert_eq!(
        post(&mut gate, "/gate/lock", &one, &json!({}), NOW + 31).status,
        204
    );
    assert!(!passes(&mut gate, &one, "anna", NOW + 32));
    assert!(passes(&mut gate, &two, "anna", NOW + 32));
}

#[test]
fn strange_requests_are_refused() {
    let read = |text: &str| http::read(&mut text.as_bytes());
    assert!(read("GET /check HTTP/1.1\r\nHost: x\r\n\r\n").is_some());
    let body =
        read("POST /gate/code HTTP/1.1\r\nContent-Length: 12\r\n\r\n{\"code\":\"1\"}rest").unwrap();
    assert_eq!(body.text("code"), "1");
    for text in [
        "",
        "GET /check HTTP/1.1\r\n",
        "hello\r\n\r\n",
        "POST / HTTP/1.1\r\nContent-Length: 99999999\r\n\r\n",
        "POST / HTTP/1.1\r\nContent-Length: 5\r\n\r\nab",
        "POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
    ] {
        assert!(read(text).is_none(), "{text}");
    }
    // Two names of a user: neither counts.
    let two = read("GET /check HTTP/1.1\r\nRemote-User: a\r\nRemote-User: b\r\n\r\n").unwrap();
    assert_eq!(two.user(), "");
}

#[test]
fn the_secret_is_made_once_and_shown_once() {
    let b = Bench::new();
    fsutil::create_private_dir(&b.paths.state_dir()).unwrap();
    let settings = super::super::Settings {
        enabled: true,
        host: Some(HOST.to_owned()),
        unlock_days: 7,
        ..super::super::Settings::default()
    };
    let mut out = Vec::new();
    let mut make = |anew| enroll(&b.paths, b.runner.as_ref(), &settings, anew, &mut out);
    make(false).unwrap();
    let first = b.read("var/lib/axiom/web-gate.json");
    assert!(make(false).is_err());
    make(true).unwrap();
    assert_ne!(first, b.read("var/lib/axiom/web-gate.json"));
    let secret: Secret = serde_json::from_str(&first).unwrap();
    let shown = String::from_utf8(out).unwrap();
    assert!(shown.contains(&format!("secret={}&issuer=AXIOM", secret.code)));
    assert!(Gate::new(secret, b.dir.path().join("s")).is_ok());
}

#[test]
fn an_unlocked_browser_sees_the_others_and_can_lock_each() {
    let b = Bench::new();
    let mut gate = gate(&b);
    let code = |now: i64| json!({"code": keys::code(RFC, now / 30), "name": "Firefox, Linux"});
    let phone = enter(&mut gate, NOW);
    let answer = post(&mut gate, "/gate/code", "", &code(NOW + 60), NOW + 60);
    let laptop = answer
        .header("Set-Cookie")
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let list = |gate: &mut Gate, cookie: &str, now: i64| -> Value {
        let more = format!("\r\nCookie: {cookie}");
        let answer = gate.answer(&ask("GET", "/gate/state", &more, &json!({})), now);
        let mut state: Value = serde_json::from_slice(&answer.unwrap().body).unwrap();
        state["browsers"].take()
    };
    // Who is locked out learns nothing.
    assert_eq!(list(&mut gate, "", NOW), Value::Null);
    assert!(passes(&mut gate, &phone, "anna", NOW + 7200));
    let seen = list(&mut gate, &laptop, NOW + 7200);
    assert_eq!(seen.as_array().unwrap().len(), 2);
    assert_eq!(
        (&seen[0]["here"], &seen[0]["seen"]),
        (&json!(false), &json!(NOW + 7200))
    );
    assert_eq!(
        (&seen[1]["here"], &seen[1]["name"]),
        (&json!(true), &json!("Firefox, Linux"))
    );
    assert!(!phone.contains(seen[0]["id"].as_str().unwrap()));
    let that = json!({"id": seen[0]["id"]});
    // Without a session of its own nobody locks another.
    post(&mut gate, "/gate/lock", "", &that, NOW + 7200);
    assert!(passes(&mut gate, &phone, "anna", NOW + 7200));
    let status = post(&mut gate, "/gate/lock", &laptop, &that, NOW + 7200).status;
    assert_eq!(status, 204);
    assert!(!passes(&mut gate, &phone, "anna", NOW + 7200));
    assert!(passes(&mut gate, &laptop, "anna", NOW + 7200));
    let again = post(&mut gate, "/gate/lock", &laptop, &that, NOW + 7200).status;
    assert_eq!(again, 404);
    // Without a name it is the own one.
    post(&mut gate, "/gate/lock", &laptop, &json!({}), NOW + 7200);
    assert!(!passes(&mut gate, &laptop, "anna", NOW + 7200));
}

/// Signed once with `openssl`; the private key was thrown away.
#[test]
fn a_passkey_with_rsa_is_taken_too() {
    let spki = keys::from_base64(concat!(
        "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAo_-RrRTVRCc3o7rIFLTnVO2YeGI9jPn2Uqv4",
        "1rWFZXRpp4zn2FOO3THRdhmHht0mjGBfZ_7etkz2ohjQELzlC4NXU-p_gve47AwM03irjb3hn_i1Ji4F",
        "ZEDN9-5qKsbH1-ZRZ8VWaLbsAkwhM0yLI6hOLtwbo_ly0xCL9sVRY-_JEmBQ5iczeaJqDNafzZAgLqBl",
        "RTPXkaVn-NV4kX0UsW6OejDlsMvE_6G5FwsR7sMQV8X4gTI1Dvs4RDnX5YTTJyhyZWg8SPz2LPIv1V8h",
        "mUsdFcN0kc7zyEZFzp0oujDV2a8bER37l-HCt_MZgtwkQl5sQxrOpej3BS8NFYS-BQIDAQAB",
    ))
    .unwrap();
    let signature = keys::from_base64(concat!(
        "Y_6LMuDkIXR0nnQDC1zNPajbY_7iJjrsPyRZn_NIHRLopfp9BxPnzVfX-NOdmmQ5IRADZ7ypphAk4bRR",
        "dvY9P2IlpynZ-Y-X89uUlgmLA1cnzPtiDPdsVyWtrvBFY1x5EZjw7pg-ucmH2_YW11ZOrXuT75B9gpdQ",
        "TruYATT_m8r_pU-Mk_VuAmBb3C5NNfF5L_DSf6KA6tSOMjmCb3kuuPxhRx8GH1sPU103Delaja3KGXZf",
        "YlcAAPjtM28e3OOOaZQ9MvgXDQt0CdTxPVMEbVpCfzN4Itq76kaXROeFvzEtgHXXtnoDs1o2zQMptUHM",
        "RsEOvniECRXOD14PynFsZg",
    ))
    .unwrap();
    let key = keys::public(&spki).unwrap();
    let sha = ring::digest::digest(&ring::digest::SHA256, b"example.org");
    let mut auth = sha.as_ref().to_vec();
    auth.extend_from_slice(&[5, 0, 0, 0, 0]);
    let client = br#"{"type":"webauthn.get"}"#;
    assert!(keys::signed(&key, "example.org", &auth, client, &signature));
    assert!(!keys::signed(
        &key,
        "example.org",
        &auth,
        b"other",
        &signature
    ));
    assert!(keys::public(&spki[..spki.len() - 1]).is_none());
}

#[test]
fn only_an_unlocked_browser_leaves_a_wish() {
    let b = Bench::new();
    let mut gate = gate(&b);
    let folder = b.dir.path().join("wishes");
    gate.wishes = Some(folder.clone());
    let pause = json!({"what": "pause", "minutes": "60"});
    assert_eq!(post(&mut gate, "/gate/wish", "", &pause, NOW).status, 403);
    let cookie = enter(&mut gate, NOW);
    assert_eq!(
        post(&mut gate, "/gate/wish", &cookie, &pause, NOW).status,
        202
    );
    let days = json!({"what": "pause", "minutes": "99999"});
    assert_eq!(
        post(&mut gate, "/gate/wish", &cookie, &days, NOW).status,
        400
    );
    let unknown = json!({"what": "shell", "key": "x"});
    assert_eq!(
        post(&mut gate, "/gate/wish", &cookie, &unknown, NOW).status,
        400
    );
    // An action needs an unlock within the hour, muting does not (V-325).
    let act = json!({"what": "restart", "key": "blog"});
    let later = NOW + 3600;
    assert_eq!(
        post(&mut gate, "/gate/wish", &cookie, &act, later).status,
        403
    );
    assert_eq!(
        post(&mut gate, "/gate/wish", &cookie, &pause, later).status,
        202
    );
    let again = enter(&mut gate, later);
    assert_eq!(
        post(&mut gate, "/gate/wish", &again, &act, later).status,
        202
    );
    let left = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(left.len(), 3);
    assert!(left.iter().all(|w| w.contains("\"by\":\"anna\"")));
}
