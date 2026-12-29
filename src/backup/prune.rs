//! Retention, pruning and the housekeeping after a backup.

use super::{
    AIO_ARCHIVE_NAMES, Backup, EMERGENCY_KEEP_DAILY, EMERGENCY_KEEP_MONTHLY, SYNC_LIMIT, ended,
    retention, status_of,
};

impl Backup<'_> {
    pub(super) fn prune(&mut self, daily: u32, monthly: u32) -> bool {
        self.prune_states_with(daily, monthly) == 0
            && self
                .borg_words(self.settings.compact_limit, &["compact"])
                .success()
    }

    /// Frees space on a full disk. `Ok(report)` when the disk is fine
    /// afterwards (the report is empty if nothing was needed), `Err(report)`
    /// when it is still full, unreadable or Borg failed.
    pub(super) fn free_space_if_full(&mut self) -> std::result::Result<String, String> {
        let Some((used, before)) = self.disk_full() else {
            return Ok(String::new());
        };
        if used.is_none() {
            return Err(format!("{before}. Nothing was pruned"));
        }
        self.phase("borg-prune-disk-full");
        self.env.logger.warn(&format!(
            "{before}; pruning with the normal retention ({} daily, {} monthly) first.",
            self.settings.keep_daily, self.settings.keep_monthly
        ));
        if !self.prune(self.settings.keep_daily, self.settings.keep_monthly) {
            return Err(format!(
                "{before}; prune or compact with the normal retention failed"
            ));
        }
        let Some((used, now)) = self.disk_full() else {
            return Ok(format!(
                "{before}; prune and compact with the normal retention freed enough space"
            ));
        };
        if used.is_none() {
            return Err(format!("{before}; after the normal prune {now}"));
        }
        // The emergency retention is never longer than the normal one.
        let emergency_daily = EMERGENCY_KEEP_DAILY.min(self.settings.keep_daily);
        let emergency_monthly = EMERGENCY_KEEP_MONTHLY.min(self.settings.keep_monthly);
        self.env.logger.warn(&format!(
            "{now} after the normal prune; pruning with the emergency retention ({emergency_daily} daily, {emergency_monthly} monthly)."
        ));
        if !self.prune(emergency_daily, emergency_monthly) {
            return Err(format!(
                "{before}; prune or compact with the emergency retention failed"
            ));
        }
        let emergency = format!("{emergency_daily} daily, {emergency_monthly} monthly");
        match self.disk_full() {
            None => Ok(format!(
                "{before}; the emergency retention ({emergency}) freed enough space"
            )),
            Some((_, still)) => Err(format!(
                "{before}; still {still} after the emergency retention ({emergency})"
            )),
        }
    }

    pub(super) fn housekeeping(&mut self) -> (i32, i32, i32) {
        self.phase("borg-prune");
        let mut prune = self.prune_states();
        if prune == 0 {
            prune = self.remove_checkpoints();
        }
        self.phase("borg-compact");
        let compact = status_of(&self.borg_words(self.settings.compact_limit, &["compact"]));
        self.phase("final-sync");
        let sync = self.sync(SYNC_LIMIT);
        (prune, compact, sync)
    }

    /// Deletes what interrupted runs left behind (V-247): `….checkpoint`
    /// archives of this host's series that are older than a day. Borg hides
    /// them, so the retention never sees them; only after a successful run,
    /// else a checkpoint may be the progress of a first large backup. Returns
    /// the worst status of the list and delete calls.
    pub(super) fn remove_checkpoints(&mut self) -> i32 {
        let listed = self.borg_words(
            self.settings.prune_limit,
            &["list", "--short", "--consider-checkpoints"],
        );
        let status = status_of(&listed);
        if status >= 2 {
            return status;
        }
        // The stamps of the archive names are UTC.
        let cutoff = crate::timefmt::format_epoch(
            (self.clock)() - 86_400,
            &jiff::tz::TimeZone::UTC,
            "%Y%m%d_%H%M%S",
        );
        let old: Vec<String> = listed
            .stdout
            .lines()
            .map(str::trim)
            .filter(|name| {
                retention::checkpoint_base(name)
                    .and_then(|base| retention::stamp_of(base, &self.settings.hostname))
                    .is_some_and(|stamp| stamp < cutoff)
            })
            .map(str::to_owned)
            .collect();
        let mut worst = status;
        for name in old {
            let target = format!("::{name}");
            let out = self.borg_words(self.settings.prune_limit, &["delete", "--list", &target]);
            worst = worst.max(status_of(&out));
        }
        worst
    }

    /// The archives of one run are
    /// kept or removed together, AIO's included (V-141). Returns the worst
    /// status of the list and delete calls.
    pub(super) fn prune_states(&mut self) -> i32 {
        self.prune_states_with(self.settings.keep_daily, self.settings.keep_monthly)
    }

    /// The same with a given retention (the emergency one). Every suffix is a
    /// series of its own, the services of older nights too, so that archives
    /// of one run with different stamps never replace each other; the states
    /// are the days and months over all series. Returns the worst status of
    /// the list and delete calls.
    pub(super) fn prune_states_with(&mut self, daily: u32, monthly: u32) -> i32 {
        let host = self.settings.hostname.clone();
        // Every archive of the repository; what is not ours has no stamp
        // of these series and stays untouched.
        let listed = self.borg_words(self.settings.prune_limit, &["list", "--short"]);
        let status = status_of(&listed);
        if status >= 2 {
            return status;
        }
        let names: Vec<String> = listed.stdout.lines().map(|n| n.trim().to_owned()).collect();
        // (series, stamp) of an archive: this host's, AIO's three.
        let classify = |name: &str| -> Option<(String, String)> {
            if let Some((stamp, suffix)) = retention::series_of(name, &host) {
                return Some((format!("host{suffix}"), stamp));
            }
            AIO_ARCHIVE_NAMES.iter().find_map(|aio| {
                retention::stamp_of(name, aio).map(|stamp| (format!("aio-{aio}"), stamp))
            })
        };
        let mut keys: Vec<String> = names
            .iter()
            .filter_map(|n| classify(n).map(|(key, _)| key))
            .collect();
        keys.sort();
        keys.dedup();
        let series: Vec<Vec<String>> = keys
            .iter()
            .map(|key| {
                names
                    .iter()
                    .filter_map(|n| classify(n))
                    .filter(|(k, _)| k == key)
                    .map(|(_, stamp)| stamp)
                    .collect()
            })
            .collect();
        let kept = retention::keep(
            &series,
            &ended(&keys, &series),
            daily as usize,
            monthly as usize,
        );
        let mut worst = status;
        for name in &names {
            let Some((key, stamp)) = classify(name) else {
                continue;
            };
            let Some(index) = keys.iter().position(|k| *k == key) else {
                continue;
            };
            if kept[index].contains(&stamp) {
                continue;
            }
            let target = format!("::{name}");
            let out = self.borg_words(self.settings.prune_limit, &["delete", "--list", &target]);
            worst = worst.max(status_of(&out));
        }
        worst
    }
}
