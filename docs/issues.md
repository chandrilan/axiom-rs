# Issues

Problems seen in use. Proposals and wishes stay in `proposals.md`. A new problem is written down and pushed here first, before it is worked on (operator 2027-01-02). An entry is deleted when its fix is released. The next free ID is I-17.

| ID | Seen | Problem | Cause | State |
|----|------|---------|-------|-------|
| I-9 | 2027-01-02 | Night tests of 0.71.0: "History archive … is unavailable … database is locked" once while the disk was busy; that process ran without history. Everything else passed. | Seen once: the run again of 0.71.0 and one of 0.70.2 passed all scenarios (2027-01-02). The exact step that met the lock is not known. | fixed on `main`, not released |
| I-10 | 2027-01-02 | Card of a night: two rows "Pi copy", 20 min and 1 s, with nothing that tells them apart. | Every session of the Pi gets a row of its own; its time and how it ended (ok, paused) are not shown. The second session ran 25 minutes after the first and ended after 1 s with 386 B (server log); why the Pi asked again is not known yet. | fixed on `main`, not released |
| I-11 | 2027-01-02 | Phone: the arrow of "Borg backup" stands alone on a second line. | A normal space before the arrow. | fixed on `main`, not released |
| I-12 | 2027-01-02 | Backup view: 499 GB but only 194 MB new is not understood. | Nothing says what "New" counts. | fixed on `main`, not released |
| I-13 | 2027-01-02 | "Away last night" shows 5 min instead of the usual 2 min after a night with a restart, marked as long. | The list adds up every standstill of the night, the backup's and the restart's. | fixed on `main`, not released |
| I-14 | 2027-01-02 | Backup view: "The last fetch of the Pi moved 386 B … probably mostly data that compact wrote" after a night with a real fetch of 20 min. | Only the last session counts, here one of 1 s with nothing new; the guess is shown for any amount. | fixed on `main`, not released |
| I-15 | 2027-01-02 | Resources, newest point: every opened row says "No programs were noted for this time." | The programs of that minute were not there yet. | fixed on `main`, not released |
| I-16 | 2027-01-02 | Phone, Resources, details of memory, range 1 min, scrolled down so that two charts fill the screen: the page jerks a little up and down again and again. Further up it stands still. Other views and ranges not tried. | With every value the charts are built anew and are lower until drawn. | fixed on `main`, not released |
