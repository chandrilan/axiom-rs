//! What a run of a one-shot unit used (V-665). Its cgroup is made anew with
//! every run, and one look a minute sees only what had run until then. So the
//! monitor, the tick and its jobs say at their end what they used, with the
//! programs they waited for, and the sample of the minute adds that up.

use crate::paths::Paths;
use std::collections::BTreeMap;
use std::fs;

/// The units whose runs report themselves.
const UNITS: [&str; 2] = ["axiom-monitor", "axiom-tick"];

/// Adds what this process used to the sum of its unit, if it runs in one of
/// [`UNITS`]. One file per unit and command, and the lock of a job keeps two
/// of a command apart.
pub fn report(paths: &Paths, args: &[String]) {
    let root = paths.root();
    let group = fs::read_to_string(root.join("proc/self/cgroup")).unwrap_or_default();
    let unit = UNITS
        .iter()
        .find(|u| group.trim_end().ends_with(&format!("/{u}.service")));
    let (Some(unit), Some(command)) = (unit, args.first()) else {
        return;
    };
    let stat = fs::read_to_string(root.join("proc/self/stat")).unwrap_or_default();
    let Some(ticks) = ticks(&stat) else {
        return;
    };
    let command: String = command
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    let file = paths.run_dir().join(format!("used.{unit}.{command}"));
    let before = fs::read_to_string(&file)
        .ok()
        .and_then(|t| t.trim().parse::<u64>().ok())
        .unwrap_or(0);
    // Only for the charts: a sum that cannot be written is left as it is.
    let _ = crate::fsutil::write_atomic(&file, format!("{}\n", before + ticks).as_bytes(), 0o600);
}

/// Hundredths of a second in `/proc/PID/stat`: its own (user, system) and
/// those of the children it waited for.
fn ticks(stat: &str) -> Option<u64> {
    let fields = stat.rsplit_once(") ")?.1.split(' ').collect::<Vec<_>>();
    fields
        .get(11..15)?
        .iter()
        .map(|f| f.parse::<u64>().ok())
        .sum()
}

/// Puts the reported sums in place of the counters of the cgroups, in
/// microseconds as those count.
pub(super) fn counters(paths: &Paths, counters: &mut BTreeMap<String, u64>) {
    let Ok(entries) = fs::read_dir(paths.run_dir()) else {
        return;
    };
    let mut sums: BTreeMap<&str, u64> = BTreeMap::new();
    // V-768: the cockpit page runs in the unit of the timer, but is its own line.
    let page = format!("used.{}.web", UNITS[1]);
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(unit) = name.to_str().and_then(|n| {
            if n == page {
                return Some(&"axiom-web");
            }
            UNITS.iter().find(|u| n.starts_with(&format!("used.{u}.")))
        }) else {
            continue;
        };
        if let Some(ticks) = fs::read_to_string(entry.path())
            .ok()
            .and_then(|t| t.trim().parse::<u64>().ok())
        {
            *sums.entry(unit).or_default() += ticks;
        }
    }
    for (unit, ticks) in sums {
        counters.insert(format!("u.cpu:{unit}"), ticks * 10_000);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn runs_of_a_one_shot_unit_add_up() {
        let b = Bench::new();
        fs::create_dir_all(b.paths.run_dir()).unwrap();
        b.write("proc/self/cgroup", "0::/system.slice/axiom-tick.service\n");
        b.write(
            "proc/self/stat",
            "7 (axiom web) S 1 7 7 0 -1 0 0 0 0 0 100 20 300 40 20 0 1 0 5 0 0\n",
        );
        let args = |a: &str| vec![a.to_owned()];
        report(&b.paths, &args("web"));
        report(&b.paths, &args("web"));
        report(&b.paths, &args("tick"));
        let mut found = BTreeMap::from([("u.cpu:axiom-tick".to_owned(), 5)]);
        counters(&b.paths, &mut found);
        assert_eq!(found["u.cpu:axiom-tick"], 460 * 10_000);
        assert_eq!(found["u.cpu:axiom-web"], 2 * 460 * 10_000);
        // By hand, in a session of a user: nothing is counted.
        b.write("proc/self/cgroup", "0::/user.slice/session-1.scope\n");
        report(&b.paths, &args("monitor"));
        counters(&b.paths, &mut found);
        assert!(!found.contains_key("u.cpu:axiom-monitor"));
    }
}
