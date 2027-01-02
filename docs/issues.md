# Issues

Problems seen in use. Proposals and wishes stay in `proposals.md`. A new problem is written down and pushed here first, before it is worked on (operator 2027-01-02). An entry is deleted when its fix is released.

| ID | Seen | Problem | Cause | State |
|----|------|---------|-------|-------|
| I-1 | 2027-01-02 | Card after the restart: "Reboot failed (status 143)". | The restart ends its own step (SIGTERM). V-715 corrects the status for the report only; the history event and the log keep 143. | fixed on `main`, not released |
| I-2 | 2027-01-02 | Card of the running night: "Services offline 0 s", running steps look finished and their times stand still. | The live state gave the start of the run as the start of the current phase. | fixed on `main`, not released, seen in a browser with invented data only |
| I-3 | 2027-01-02 | Minutes without a log line look like a hang. | `borg create --json` prints at the end; the wait for AIO noted every 5 minutes. | fixed on `main`, not released |
| I-4 | 2027-01-02 | Live "Services offline" is longer than the real standstill. | Counted from the start of the backup, not from the first stop. | fixed on `main`, not released, seen in a browser with invented data only |
| I-6 | 2027-01-02 | Backup view: only two rows show sizes, and "All together" does not hold Nextcloud. | One archive holds all services, AIO has its own; the page says neither. | fixed on `main` (V-786), not released |
| I-8 | 2027-01-02 | Space view: +1.0 TB in one night and -1.1 TB in the next for Nextcloud; 51.7 GB move from Samba to Jellyfin and back. | Probably the owner of a folder follows the containers that exist at the moment of the measurement (a helper of AIO that mounts the backup disk). | fixed on `main`, not released |
| I-7 | 2027-01-02 | The size of the last fetch of the Pi is too small after a paused session. | rsync counts its own session only. | fixed on `main`, not released |
