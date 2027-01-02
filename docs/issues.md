# Issues

Problems seen in use. Proposals and wishes stay in `proposals.md`. A new problem is written down and pushed here first, before it is worked on (operator 2027-01-02). An entry is deleted when its fix is released. The next free ID is I-10.

| ID | Seen | Problem | Cause | State |
|----|------|---------|-------|-------|
| I-9 | 2027-01-02 | Night tests of 0.71.0: "History archive … is unavailable … database is locked" once while the disk was busy; that process ran without history. Everything else passed. | Seen once: the run again of 0.71.0 and one of 0.70.2 passed all scenarios (2027-01-02). The exact step that met the lock is not known. | open, V-787 |
