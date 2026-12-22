//! Reading `smartctl -j` output (V-027), one parser for the server and the
//! Pi. The output of the program is the contract: anything that is not
//! smartctl JSON of format version 1 is an error, never a silent "healthy".

use serde_json::Value;
use std::collections::HashMap;

/// The attributes of one `smartctl -j -A` table.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Attributes {
    /// id → raw value (the leading digits of the raw string, as printed)
    pub raw: HashMap<u32, i64>,
    /// id → normalized value
    pub normalized: HashMap<u32, i64>,
}

impl Attributes {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.raw.is_empty()
    }
}

/// The health log of an `NVMe` disk (`nvme_smart_health_information_log`).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Nvme {
    /// A bit field; every set bit is a warning of the disk itself.
    pub critical_warning: i64,
    pub available_spare: i64,
    pub available_spare_threshold: i64,
    /// Used life in percent (may exceed 100).
    pub percentage_used: i64,
    pub media_errors: i64,
}

/// What one `smartctl -j -H -A` call said.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// `smart_status.passed`, if the program answered the health question
    pub passed: Option<bool>,
    pub attributes: Attributes,
    /// `temperature.current` (degrees Celsius), as every disk type gives it
    pub temperature: Option<i64>,
    /// The health log of an `NVMe` disk
    pub nvme: Option<Nvme>,
    /// The most serious message of the program ("Unknown USB bridge …")
    pub message: Option<String>,
}

/// What the exit status of `smartctl` says about the disk itself. The status
/// is a bit field: a failing disk ends with 8 although the output is
/// complete, so it must never be read as "the call failed" (V-238).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Bit 3: the disk says that it is failing.
    Failing,
    /// Bit 4: a prefailure attribute is at or below its threshold.
    Prefail,
    /// Bit 7: the self-test log has errors.
    SelfTest,
    /// Bit 6: the error log has entries.
    ErrorLog,
}

/// The most serious verdict in an exit status, if there is one.
#[must_use]
pub fn verdict(status: i32) -> Option<Verdict> {
    [
        (8, Verdict::Failing),
        (16, Verdict::Prefail),
        (128, Verdict::SelfTest),
        (64, Verdict::ErrorLog),
    ]
    .into_iter()
    .find_map(|(bit, verdict)| (status & bit != 0).then_some(verdict))
}

fn leading_number(text: &str) -> i64 {
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().unwrap_or(0)
}

/// The most serious message: the first error, else the first message.
fn message(root: &Value) -> Option<String> {
    let messages = root.pointer("/smartctl/messages")?.as_array()?;
    let text = |m: &&Value| m.get("string").and_then(Value::as_str).map(str::to_owned);
    messages
        .iter()
        .filter(|m| m.get("severity").and_then(Value::as_str) == Some("error"))
        .find_map(|m| text(&m))
        .or_else(|| messages.iter().find_map(|m| text(&m)))
}

/// The `NVMe` health log, if the output has one. A log that lacks a field is an
/// unknown format, not a healthy disk.
fn nvme(root: &Value) -> Result<Option<Nvme>, String> {
    let Some(log) = root.get("nvme_smart_health_information_log") else {
        return Ok(None);
    };
    let field = |name: &str| {
        log.get(name)
            .and_then(Value::as_i64)
            .ok_or_else(|| format!("nvme_smart_health_information_log lacks {name}"))
    };
    Ok(Some(Nvme {
        critical_warning: field("critical_warning")?,
        available_spare: field("available_spare")?,
        available_spare_threshold: field("available_spare_threshold")?,
        percentage_used: field("percentage_used")?,
        media_errors: field("media_errors")?,
    }))
}

/// Reads the output of `smartctl -j -H -A`. JSON without a table (the disk
/// did not answer) gives an empty [`Report`]; output that is not smartctl JSON
/// of format version 1 is an error.
///
/// # Errors
///
/// A text with the reason, if the output has an unknown format.
pub fn parse(output: &str) -> Result<Report, String> {
    let root: Value = serde_json::from_str(output).map_err(|e| format!("not JSON: {e}"))?;
    if root
        .pointer("/json_format_version/0")
        .and_then(Value::as_u64)
        != Some(1)
    {
        return Err("unsupported smartctl JSON format version".to_owned());
    }
    let mut report = Report {
        passed: root
            .pointer("/smart_status/passed")
            .and_then(Value::as_bool),
        message: message(&root),
        temperature: root.pointer("/temperature/current").and_then(Value::as_i64),
        nvme: nvme(&root)?,
        ..Report::default()
    };
    let Some(section) = root.get("ata_smart_attributes") else {
        return Ok(report);
    };
    let table = section
        .get("table")
        .and_then(Value::as_array)
        .ok_or_else(|| "ata_smart_attributes without a table".to_owned())?;
    for entry in table {
        let (Some(id), Some(normalized), Some(raw)) = (
            entry
                .get("id")
                .and_then(Value::as_u64)
                .and_then(|id| u32::try_from(id).ok()),
            entry.get("value").and_then(Value::as_i64),
            entry.pointer("/raw/string").and_then(Value::as_str),
        ) else {
            return Err("an attribute entry lacks id, value or raw.string".to_owned());
        };
        report.attributes.normalized.insert(id, normalized);
        report.attributes.raw.insert(id, leading_number(raw));
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::json_fixture;

    fn sample(name: &str) -> Report {
        parse(&json_fixture("srv", name)).unwrap()
    }

    #[test]
    fn the_table_gives_raw_and_normalized_values() {
        let sdb = sample("smartctl-j-h-a-dev-sdb.txt");
        assert_eq!(sdb.passed, Some(true));
        assert_eq!(
            sdb.attributes.raw[&194], 23,
            "only the first number of the raw string"
        );
        assert_eq!(sdb.attributes.raw[&5], 1);
        assert_eq!(sdb.attributes.raw[&9], 12530);
        assert_eq!(sdb.attributes.normalized[&199], 200);
        let sda = sample("smartctl-j-h-a-dev-sda.txt");
        assert_eq!(sda.attributes.normalized[&233], 50);
        assert_eq!(sda.attributes.raw[&233], 8_472_493);
        let sdc = sample("smartctl-j-h-a-dev-sdc.txt");
        assert_eq!(
            sdc.attributes.raw[&9], 11070,
            "hours of an \"11070h+27m+31.936s\" raw string"
        );
    }

    #[test]
    fn a_usb_bridge_error_has_no_table_but_a_message() {
        let plain = sample("smartctl-j-h-a-dev-sdd.txt");
        assert!(plain.attributes.is_empty());
        assert_eq!(plain.passed, None);
        assert_eq!(
            plain.message.as_deref(),
            Some("/dev/sdd: Unknown USB bridge [0x0bda:0x9201 (0xf200)]")
        );
        let sat = sample("smartctl-j-h-a-d-sat-dev-sdd.txt");
        assert!(!sat.attributes.is_empty());
        assert_eq!(sat.attributes.raw[&9], 12205);
    }

    #[test]
    fn the_pi_disk_reads_like_the_server_disks() {
        let pi = parse(&json_fixture("pi", "smartctl-j-h-a-d-sat-dev-sda.txt")).unwrap();
        assert_eq!(pi.passed, Some(true));
        assert_eq!(pi.attributes.raw[&197], 0);
        assert_eq!(pi.attributes.raw[&199], 0);
    }

    // No NVMe disk is available to record: this is the layout that smartctl
    // documents for `-j -H -A` (see DECISIONS.md, V-057).
    const NVME: &str = r#"{"json_format_version":[1,0],"smart_status":{"passed":true},
        "temperature":{"current":41},
        "nvme_smart_health_information_log":{"critical_warning":0,"temperature":41,
        "available_spare":100,"available_spare_threshold":10,"percentage_used":3,
        "media_errors":2,"num_err_log_entries":0}}"#;

    #[test]
    fn an_nvme_log_and_the_temperature_are_read() {
        let report = parse(NVME).unwrap();
        assert!(report.attributes.is_empty());
        assert_eq!(report.temperature, Some(41));
        assert_eq!(
            report.nvme,
            Some(Nvme {
                critical_warning: 0,
                available_spare: 100,
                available_spare_threshold: 10,
                percentage_used: 3,
                media_errors: 2,
            })
        );
        assert_eq!(sample("smartctl-j-h-a-dev-sdb.txt").nvme, None);
        let broken = NVME.replace("\"media_errors\":2,", "");
        assert!(parse(&broken).unwrap_err().contains("media_errors"));
    }

    #[test]
    fn an_unknown_format_fails_loudly() {
        assert!(parse("no table here").unwrap_err().starts_with("not JSON"));
        assert!(parse("{}").unwrap_err().contains("format version"));
        assert!(
            parse(r#"{"json_format_version":[2,0]}"#)
                .unwrap_err()
                .contains("format version")
        );
        let broken = r#"{"json_format_version":[1,0],"ata_smart_attributes":{"table":[{"id":5}]}}"#;
        assert!(parse(broken).unwrap_err().contains("lacks"));
        let no_table = r#"{"json_format_version":[1,0],"ata_smart_attributes":{}}"#;
        assert!(parse(no_table).unwrap_err().contains("without a table"));
    }
}
