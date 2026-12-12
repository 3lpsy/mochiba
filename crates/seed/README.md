# mochiba-seed

Applies a deployment's seed file at server start: the bootstrap administrator's OIDC identity,
execution profiles, providers, server-owned AI credentials with their use grants, and provider
accounts. Every record goes through the service function its administrator route calls, as the
bootstrap administrator, so validation and authorization match the API. Applying the same file
again changes nothing.

`mochiba-server` calls `apply` after migrations and bootstrap when `--seed-file` is set.
`docs/SEEDING.md` has the format.
