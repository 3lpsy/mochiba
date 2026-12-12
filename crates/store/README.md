# mochiba-store

Bounded, revisioned JSON documents on SeaORM. `Store::connect` accepts only `postgres://`,
`postgresql://` or `sqlite:` URLs and runs the migrations first. SQLite is the tested default.
`connect_with` takes the SQLite journal: `Rollback` (the default, one connection) or `Wal` (four
connections, reads proceed during a write). The mode is stored in the file, so every open sets it.
`copy_into` writes a whole copy of a SQLite database from one read snapshot (`VACUUM INTO`).

- `get`, `list`, `list_page` and `list_prefix` read live documents of one kind in ID order. Pages
  hold at most 1000 documents and 8 MiB; `list` fails rather than truncate.
- `apply` commits up to 100 `Change`s atomically. Without `expected_revision` a change creates a
  document or revives a tombstone; with it, it updates or, with no value, deletes. A stale
  revision returns `StoreError::Conflict`. Lock and serialization errors retry up to three times.
- Kinds are lowercase identifiers of at most 64 bytes, IDs at most 128 bytes, documents 1 MiB.

Users are `mochiba-server`, `mochiba-vault`, `mochiba-backup` and the binary's dev mode. The store does no
authorization. A failed connect, migration or copy returns `StoreError::Connect`, `Migration` or `Copy` with the
driver's error class and message, the URL and its credentials removed, so a failed start can log
the cause. No other error carries SQL, URLs or document values.
