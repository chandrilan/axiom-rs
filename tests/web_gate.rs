//! The service of the second lock as systemd starts it: the socket is its
//! standard input, and it ends at SIGTERM (it once hung until SIGKILL).

use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn the_service_answers_and_ends_when_told() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("gate.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    std::fs::write(
        dir.path().join("gate"),
        r#"{"host":"axiom.example.org","days":7,"code":"GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"}"#,
    )
    .unwrap();
    let mut service = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .args(["web", "gate"])
        .env("CREDENTIALS_DIRECTORY", dir.path())
        .env("STATE_DIRECTORY", dir.path())
        .stdin(Stdio::from(OwnedFd::from(listener)))
        .spawn()
        .unwrap();
    let mut stream = UnixStream::connect(&socket).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    stream
        .write_all(b"GET /check HTTP/1.1\r\nRemote-User: anna\r\n\r\n")
        .unwrap();
    let mut answer = String::new();
    let read = stream.read_to_string(&mut answer);
    let pid = rustix::process::Pid::from_child(&service);
    rustix::process::kill_process(pid, rustix::process::Signal::TERM).unwrap();
    let start = Instant::now();
    let ended = loop {
        if let Some(status) = service.try_wait().unwrap() {
            break Some(status);
        }
        if start.elapsed() > Duration::from_secs(10) {
            let _ = service.kill();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    read.unwrap();
    assert!(answer.starts_with("HTTP/1.1 302 "), "{answer}");
    assert!(answer.contains("Location: /gate/"), "{answer}");
    assert!(ended.is_some_and(|s| s.success()));
}
