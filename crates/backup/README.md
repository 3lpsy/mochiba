# Backup

A consistent copy of the server's SQLite database, written while the server runs.

`Backup::write` asks SQLite for a whole copy from one read snapshot (`VACUUM INTO`) and
puts it at `<data-dir>/backups/gatehouse.db`. The copy is built in a hidden file and renamed
when it is whole and synced, so the named file is always a complete database with no `-wal` or
`-journal` beside it. A host backup that reads the data directory while the server writes can
restore from that file.

The directory is mode 0700 and the copy 0600, both owned by the server's user and checked with
`mochiba-private-files`: the database holds the same records the server keeps private.

`Backup::run` writes a copy when the last one is older than the interval, first at start, and
stops with the server. A failed copy is logged and tried again after five minutes; the last
whole copy stays in place.

`write_once` writes a named copy the same way, only when no file of that name exists, and never
replaces it: the server keeps `backups/gatehouse-pre-0.6.0.db` (`PRE_RESEAL_FILE`) from before it
first reseals credentials an earlier version sealed.

Callers: `mochiba-server`, when `--backup-enabled` is set, and at start for the pre-reseal copy
(`docs/DEPLOYMENT.md`).
