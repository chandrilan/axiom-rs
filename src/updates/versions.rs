//! Version-jump hints (V-009, V-035, V-262): one line in the nightly message
//! when a software of `versions.d` made a jump since the night before. Hints
//! only: nothing here fails a run, alarms or blocks, and the first night only
//! records.

use super::Updates;
use crate::versions::{self, spec};

impl Updates<'_> {
    /// Adds a `version_hint` fact per jump. Best effort.
    pub(super) fn version_hints(&self) {
        let components = spec::load(self.env.paths).components;
        for jump in versions::night_jumps(self.env.runner, self.env.paths, &components) {
            let kind = if jump.major { "major" } else { "minor" };
            let notes = if crate::upgrade_notes::has(&jump.id) {
                format!("; 'axiom versions notes {}'", jump.id)
            } else {
                String::new()
            };
            self.env.facts.add(
                self.env.logger,
                "version_hint",
                &format!(
                    "{} {} → {} ({kind} jump{notes})",
                    jump.title, jump.old, jump.new
                ),
            );
        }
    }
}
