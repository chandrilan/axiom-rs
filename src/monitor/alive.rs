//! The sign of life for a service outside this machine (V-028).
//!
//! Every check of AXIOM runs on the machine it checks: a server without power
//! cannot say so. The other way round works: each monitor run calls
//! `HEARTBEAT_URL`, and the service behind it alarms when the calls stop.
//! Without the setting nothing happens, and a call that fails is only a line
//! in the log: the missing call is the message.

use super::Outcome;
use crate::log::Logger;
use crate::notify::Http;

/// Calls `url` (empty: off) after a run that did its work. A run that failed
/// or found another one still active is no sign of life.
pub fn call(url: &str, outcome: Option<&Outcome>, http: &dyn Http, logger: &Logger) {
    if url.is_empty() || matches!(outcome, None | Some(Outcome::Skipped)) {
        return;
    }
    // The address is the key to the check: it never goes into the log.
    let problem = match http.get(url) {
        Ok(status) if (200..300).contains(&status) => {
            logger.debug("Sign of life sent (HEARTBEAT_URL).");
            return;
        }
        Ok(status) => format!("HTTP {status}"),
        Err(error) => error.replace(url, "HEARTBEAT_URL"),
    };
    logger.warn(&format!(
        "The sign of life could not be sent ({problem}); if this lasts, the service outside reports this machine as silent."
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;
    use std::sync::Mutex;

    struct Net {
        reply: Result<u16, String>,
        asked: Mutex<Vec<String>>,
    }
    impl Http for Net {
        fn put_json(&self, _: &str, _: &str, _: &str) -> Result<u16, String> {
            unreachable!()
        }
        fn post_text(&self, _: &str, _: &str, _: &str, _: &str) -> Result<u16, String> {
            unreachable!()
        }
        fn get(&self, url: &str) -> Result<u16, String> {
            self.asked.lock().unwrap().push(url.to_owned());
            self.reply.clone()
        }
    }

    const URL: &str = "https://hc.example.org/secret-id";

    fn calls(url: &str, outcome: Option<&Outcome>, reply: Result<u16, String>) -> (usize, String) {
        let bench = Bench::new();
        let net = Net {
            reply,
            asked: Mutex::default(),
        };
        call(url, outcome, &net, &bench.logger);
        let asked = net.asked.lock().unwrap().len();
        (asked, bench.log.text())
    }

    #[test]
    fn without_an_address_nothing_happens_and_nothing_is_said() {
        let quiet = Outcome::Quiet("hold".to_owned());
        assert_eq!(calls("", Some(&quiet), Ok(200)), (0, String::new()));
    }

    #[test]
    fn a_finished_run_calls_also_during_a_pause_but_no_failed_or_skipped_one() {
        let quiet = Outcome::Quiet("hold".to_owned());
        assert_eq!(calls(URL, Some(&quiet), Ok(200)).0, 1);
        assert_eq!(calls(URL, Some(&Outcome::Skipped), Ok(200)).0, 0);
        assert_eq!(calls(URL, None, Ok(200)).0, 0);
    }

    #[test]
    fn a_failed_call_is_a_log_line_without_the_address() {
        let quiet = Outcome::Quiet("hold".to_owned());
        for reply in [Ok(404), Err(format!("{URL}: connection refused"))] {
            let (_, log) = calls(URL, Some(&quiet), reply);
            assert!(log.contains("sign of life could not be sent"), "{log}");
            assert!(!log.contains("secret-id"), "{log}");
        }
    }
}
