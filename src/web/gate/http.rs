//! As much HTTP as the proxy speaks over the socket: one request per
//! connection, small limits, no chunks. The proxy has already checked and
//! rewritten what came from the network.

use serde_json::Value;
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

const HEAD: usize = 32 * 1024;
const BODY: usize = 32 * 1024;

#[derive(Clone, Debug, Default)]
pub struct Ask {
    pub method: String,
    pub path: String,
    /// What follows the `?`, as it came.
    pub query: String,
    headers: Vec<(String, String)>,
    body: Value,
}

impl Ask {
    /// A header that is there exactly once; twice counts as not there.
    pub fn header(&self, name: &str) -> &str {
        let mut all = self.headers.iter().filter(|(k, _)| k == name);
        match (all.next(), all.next()) {
            (Some((_, value)), None) => value,
            _ => "",
        }
    }

    pub fn user(&self) -> &str {
        self.header("remote-user")
    }

    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k == "cookie")
            .flat_map(|(_, v)| v.split(';'))
            .find_map(|part| part.trim().strip_prefix(name)?.strip_prefix('='))
    }

    /// A value from the address.
    pub fn value(&self, key: &str) -> String {
        self.query
            .split('&')
            .find_map(|p| p.strip_prefix(key)?.strip_prefix('='))
            .map(crate::web::search::plain)
            .unwrap_or_default()
    }

    pub fn text(&self, key: &str) -> &str {
        self.body.get(key).and_then(Value::as_str).unwrap_or("")
    }

    pub fn bytes(&self, key: &str) -> Vec<u8> {
        super::keys::from_base64(self.text(key)).unwrap_or_default()
    }

    /// Reads head and body from their bytes.
    pub fn parse(head: &str, body: &[u8]) -> Option<Self> {
        let mut lines = head.split("\r\n");
        let mut first = lines.next()?.split(' ');
        let (method, target) = (first.next()?.to_owned(), first.next()?);
        if !first.next()?.starts_with("HTTP/1.") {
            return None;
        }
        let headers = lines
            .filter(|l| !l.is_empty())
            .map(|l| {
                let (key, value) = l.split_once(':')?;
                Some((key.to_ascii_lowercase(), value.trim().to_owned()))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            method,
            path: target.split('?').next()?.to_owned(),
            query: target
                .split_once('?')
                .map_or_else(String::new, |(_, q)| q.to_owned()),
            headers,
            body: serde_json::from_slice(body).unwrap_or(Value::Null),
        })
    }
}

/// The time a whole request has to arrive.
const WHOLE: Duration = Duration::from_secs(15);

/// Reads one request; `None` if it is none or too large.
pub fn read(stream: &mut impl Read) -> Option<Ask> {
    // Each read has its own time limit; this one is for the whole request, so
    // that nobody holds a connection by sending it byte by byte.
    let began = Instant::now();
    let late = || began.elapsed() > WHOLE;
    let mut data = Vec::new();
    let mut part = [0; 4096];
    let end = loop {
        if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break end;
        }
        if data.len() > HEAD || late() {
            return None;
        }
        match stream.read(&mut part) {
            Ok(n) if n > 0 => data.extend_from_slice(part.get(..n)?),
            _ => return None,
        }
    };
    let head = String::from_utf8(data.get(..end)?.to_vec()).ok()?;
    let ask = Ask::parse(&head, &[])?;
    // The question of the proxy ("may this pass?") has no body of its own.
    if ask.path == "/check" {
        return Some(ask);
    }
    if !ask.header("transfer-encoding").is_empty() {
        return None;
    }
    let length: usize = match ask.header("content-length") {
        "" => 0,
        text => text.parse().ok().filter(|n| *n <= BODY)?,
    };
    let mut body = data.split_off(end + 4);
    while body.len() < length {
        if late() {
            return None;
        }
        match stream.read(&mut part) {
            Ok(n) if n > 0 => body.extend_from_slice(part.get(..n)?),
            _ => return None,
        }
    }
    body.truncate(length);
    Ask::parse(&head, &body)
}

#[derive(Clone, Debug)]
pub struct Answer {
    pub status: u16,
    headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn empty(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    pub fn file(kind: &str, body: &[u8]) -> Self {
        Self {
            body: body.to_vec(),
            ..Self::empty(200).with("Content-Type", kind.to_owned())
        }
    }

    pub fn json(status: u16, value: &Value) -> Self {
        Self {
            status,
            ..Self::file("application/json", value.to_string().as_bytes())
        }
    }

    pub fn with(mut self, key: &'static str, value: String) -> Self {
        self.headers.push((key, value));
        self
    }

    #[cfg(test)]
    pub fn header(&self, key: &str) -> &str {
        self.headers
            .iter()
            .find(|(k, _)| *k == key)
            .map_or("", |(_, v)| v)
    }

    pub fn write(&self, stream: &mut impl Write) -> std::io::Result<()> {
        let mut head = format!("HTTP/1.1 {} -\r\n", self.status);
        for (key, value) in &self.headers {
            let _ = write!(head, "{key}: {value}\r\n");
        }
        if self.status != 204 {
            let _ = write!(head, "Content-Length: {}\r\n", self.body.len());
        }
        head.push_str("Cache-Control: no-store\r\nConnection: close\r\n\r\n");
        stream.write_all(head.as_bytes())?;
        stream.write_all(&self.body)?;
        stream.flush()
    }
}

/// V-406: whatever arrives at the socket, no panic.
#[cfg(test)]
mod fuzz {
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn any_request_is_read_without_a_panic(
            head in "(GET|POST|x)? ?[ -~\r\n:]{0,80}(\r\n\r\n)?",
            body in proptest::collection::vec(any::<u8>(), 0..200),
        ) {
            let _ = super::Ask::parse(&head, &body);
            let _ = super::read(&mut [head.as_bytes(), &body].concat().as_slice());
        }
    }
}
