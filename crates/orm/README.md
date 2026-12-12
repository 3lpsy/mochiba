# mochiba-orm

SeaORM entities for the Gatehouse database. There is one table today, `gatehouse_documents`
(`document::Model`): a composite `(kind, id)` primary key, a positive `revision`, a JSON `body` and
an `is_deleted` tombstone flag.

`mochiba-store` is the only user. It validates keys and document size and applies revisions; this
crate performs no validation or authorization. Schema changes go in `mochiba-migrations`, and the
entity must match the migrated table.
