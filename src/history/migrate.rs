//! One-time changes to what the history holds (V-449): whoever changes how
//! something is named there adds a step here, so that it keeps one history.
//!
//! A step runs when the history is opened, until it says it is done; that is
//! recorded in the table `migrations`, which older programs do not read. The
//! schema version stays, so a rollback to an older release still reads all.

use rusqlite::{Connection, Result};
use std::collections::BTreeMap;

/// Returns false while it cannot be decided yet; then it runs again.
type Step = fn(&Connection) -> Result<bool>;

const STEPS: [(&str, Step); 1] = [("disk-names-with-serial", disk_names_with_serial)];

pub(super) fn run(connection: &Connection) -> Result<()> {
    connection.execute_batch("CREATE TABLE IF NOT EXISTS migrations (name TEXT PRIMARY KEY);")?;
    for (name, step) in STEPS {
        let known: bool = connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM migrations WHERE name = ?1)",
            [name],
            |row| row.get(0),
        )?;
        if known {
            continue;
        }
        let change = connection.unchecked_transaction()?;
        if step(&change)? {
            change.execute("INSERT OR IGNORE INTO migrations VALUES (?1)", [name])?;
        }
        change.commit()?;
    }
    Ok(())
}

/// `model-ABCD`: the model and the end of the serial number.
fn tailed(name: &str, model: &str) -> bool {
    name.strip_prefix(model)
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(|tail| tail.len() == 4 && tail.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// A disk was once named by its model alone, now by the model and the end of
/// its serial number (V-056). The readings under the old name move to the new
/// one; with two disks of one model it cannot be told whose they were, so
/// they are set aside.
fn disk_names_with_serial(connection: &Connection) -> Result<bool> {
    let mut statement = connection.prepare(
        "SELECT json_extract(data, '$.dev') AS dev, MIN(time), MAX(time) FROM events
         WHERE kind = 'smart' AND dev IS NOT NULL GROUP BY dev",
    )?;
    let names: BTreeMap<String, (i64, i64)> = statement
        .query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))?
        .collect::<Result<_>>()?;
    let mut renamed = names.is_empty();
    for (model, (_, ended)) in &names {
        let heirs: Vec<(&String, &(i64, i64))> =
            names.iter().filter(|(n, _)| tailed(n, model)).collect();
        renamed |= !heirs.is_empty();
        // Only readings that ended before every successor began; a disk
        // still measured under the short name is another one.
        if heirs.is_empty() || heirs.iter().any(|(_, (began, _))| began < ended) {
            continue;
        }
        if let [(heir, _)] = heirs[..] {
            connection.execute(
                "UPDATE events SET data = json_set(data, '$.dev', ?2)
                 WHERE kind = 'smart' AND json_extract(data, '$.dev') = ?1",
                [model, heir],
            )?;
        } else {
            connection.execute(
                "UPDATE events SET kind = 'smart-unassigned'
                 WHERE kind = 'smart' AND json_extract(data, '$.dev') = ?1",
                [model],
            )?;
        }
    }
    // Without any new name the new program has not measured yet.
    Ok(renamed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history(readings: &[(i64, &str)]) -> Connection {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch("CREATE TABLE events (time INTEGER, kind TEXT, data TEXT);")
            .unwrap();
        for (time, dev) in readings {
            add(&connection, *time, dev);
        }
        connection
    }

    fn add(connection: &Connection, time: i64, dev: &str) {
        connection
            .execute(
                "INSERT INTO events VALUES (?1, 'smart', json_object('dev', ?2, 'tc', 40))",
                (time, dev),
            )
            .unwrap();
    }

    fn names(connection: &Connection) -> Vec<String> {
        let mut statement = connection
            .prepare(
                "SELECT DISTINCT json_extract(data, '$.dev') FROM events
                 WHERE kind = 'smart' ORDER BY 1",
            )
            .unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap()
    }

    /// The failure of 2026-12-26: every disk stood twice on the page.
    #[test]
    fn a_disk_that_got_a_new_name_keeps_one_history() {
        let connection = history(&[
            (1, "TOSHIBA_MQ04UBD200"),
            (2, "TOSHIBA_MQ04UBD200"),
            (3, "TOSHIBA_MQ04UBD200-124T"),
            (1, "SSD_128-00000"),
            (2, "SSD_128-00000-8256"),
            (2, "SSD_128-00000-9HNT"),
            (1, "ST2000"),
            (9, "ST2000"),
            (5, "ST2000-AB12"),
        ]);
        run(&connection).unwrap();
        assert_eq!(
            names(&connection),
            [
                "SSD_128-00000-8256",
                "SSD_128-00000-9HNT",
                "ST2000",
                "ST2000-AB12",
                "TOSHIBA_MQ04UBD200-124T"
            ]
        );
        let aside: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM events WHERE kind = 'smart-unassigned'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(aside, 1);
    }

    #[test]
    fn it_waits_for_the_first_new_name_and_then_runs_once() {
        let connection = history(&[(1, "ST2000")]);
        run(&connection).unwrap();
        add(&connection, 2, "ST2000-AB12");
        run(&connection).unwrap();
        assert_eq!(names(&connection), ["ST2000-AB12"]);
        // Done: a disk without a serial number that turns up later stays.
        add(&connection, 3, "ST2000");
        run(&connection).unwrap();
        assert_eq!(names(&connection), ["ST2000", "ST2000-AB12"]);
    }
}
