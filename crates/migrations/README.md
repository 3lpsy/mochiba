# mochiba-migrations

SeaORM schema migrations for the Gatehouse database. `Migrator` lists them in order;
`mochiba-store` runs `Migrator::up` on every `Store::connect`, on PostgreSQL and SQLite alike.

The one migration, `m20260908_000001_documents`, creates `gatehouse_documents` with a `(kind, id)`
primary key, a binary JSON body, a tombstone flag and a check that `revision` is positive.

A shipped migration is never edited. Every schema change is a new, dated file that migrates
existing data, plus the matching entity change in `mochiba-orm`.
