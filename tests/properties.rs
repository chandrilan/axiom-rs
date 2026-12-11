//! Property tests (V-029) for the pure cores: any input, never a panic, and
//! the rules that must hold for every input.

use axiom::dyndns::addr::{valid_ipv4, valid_ipv6};
use axiom::redact::Redactor;
use axiom::schedule::{Catchup, Decision, Entry, Facts, Slot, decide};
use proptest::prelude::*;

proptest! {
    #[test]
    fn an_accepted_ipv4_is_a_public_address(value in "[0-9.]{0,20}") {
        if valid_ipv4(&value) {
            let parsed: std::net::Ipv4Addr = value.parse().expect("accepted text parses");
            prop_assert!(!parsed.is_loopback() && !parsed.is_private() && !parsed.is_link_local());
            prop_assert!(!parsed.is_unspecified() && !parsed.is_multicast());
            prop_assert_eq!(parsed.to_string(), value);
        }
    }

    #[test]
    fn an_accepted_ipv6_is_a_global_unicast_address(value in "[0-9a-fA-F:]{0,45}") {
        if valid_ipv6(&value) {
            let parsed: std::net::Ipv6Addr = value.parse().expect("accepted text parses");
            prop_assert!((0x2000..=0x3fff).contains(&parsed.segments()[0]));
        }
    }

    #[test]
    fn the_validators_never_panic(value in any::<String>()) {
        let _ = valid_ipv4(&value);
        let _ = valid_ipv6(&value);
    }

    #[test]
    fn no_registered_secret_survives_redaction(
        secret in "[A-Za-z0-9]{6,24}",
        before in "[ -~]{0,30}",
        after in "[ -~]{0,30}",
    ) {
        let redactor = Redactor::new();
        redactor.register(&secret);
        let text = format!("{before}{secret}{after}{secret}");
        prop_assert!(!redactor.apply(&text).contains(&secret));
    }

    #[test]
    fn redaction_without_a_secret_in_the_text_changes_nothing(text in "[ -~]{0,60}") {
        let redactor = Redactor::new();
        redactor.register("zzzzzzzzzz-not-in-text-zzzz");
        prop_assume!(!text.contains("zzzzzzzzzz"));
        prop_assert_eq!(redactor.apply(&text), text);
    }

    #[test]
    fn the_schedule_never_starts_one_slot_twice(
        slot_epoch in 0i64..4_000_000_000,
        start_offset in 0i64..100_000,
        every in any::<bool>(),
        busy in any::<bool>(),
        hours in 0u32..48,
    ) {
        let slot = Slot { text: "2026-12-12 03:00".to_owned(), epoch: slot_epoch };
        let entry = Entry {
            last_slot: slot.text.clone(),
            last_slot_epoch: slot_epoch,
            last_start: slot_epoch,
            pause_until: 0,
        };
        let facts = Facts {
            entry: Some(&entry),
            slot: Some(&slot),
            every,
            catchup: Catchup::Hours(hours),
            now: slot_epoch + start_offset,
            busy,
        };
        prop_assert_eq!(decide(&facts), Decision::None);
    }

    #[test]
    fn a_job_that_is_due_is_never_late_beyond_its_window(
        now in 1_000_000i64..4_000_000_000,
        late in 0i64..200_000,
        hours in 0u32..48,
    ) {
        let slot = Slot { text: "2026-12-12 03:00".to_owned(), epoch: now - late };
        let entry = Entry {
            last_slot: "2026-12-11 03:00".to_owned(),
            last_slot_epoch: now - late - 86_400,
            last_start: now - late - 86_400,
            pause_until: 0,
        };
        let facts = Facts {
            entry: Some(&entry),
            slot: Some(&slot),
            every: false,
            catchup: Catchup::Hours(hours),
            now,
            busy: false,
        };
        if decide(&facts) == Decision::Due {
            prop_assert!(late <= i64::from(hours) * 3600);
        }
    }
}
