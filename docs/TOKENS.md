# API tokens

Settings issues scoped API tokens and displays each secret once. Lists contain
only the owner's explicitly issued API tokens, their scope, expiry, revocation
state, and a digest identifier. Browser login and bootstrap tokens are excluded.
Revocation uses that identifier and never requires disclosing the token again.

An API bearer token may delegate only its permitted scope and cannot issue a child
that outlives it. Every issuance checks the current parent and account state.
A browser login session can issue tokens for up to 31 days. Copying an API token
into a browser cookie does not grant browser issuance privileges. Older stored
login tokens without a browser marker must sign in again to create API tokens;
they continue to authenticate normally until expiry or revocation.

Token scopes are also intersected with current user permissions during
authentication. Token creation cannot recover permissions removed from the user.

A seeded service token ([SEEDING.md](SEEDING.md), `[[api_tokens]]`) is the one token that never
expires. It belongs to a password-less service user, takes that user's current rights on every
request, and is refused once the user is disabled. The list marks it with `is_service: true`,
its `label` and `expires_at: null`; other tokens have `is_service: false` and a numeric
`expires_at`. It is revoked like any other token, and children it issues keep the 31-day cap.

`GET /api/v1/tokens` answers `{server_time, items, next}`; each item is `{id, principal,
expires_at, revoked, is_service, label}`. `revoked` is also true for a token ended by a password
change. `id` is the token's SHA-256 digest, the value `DELETE /api/v1/tokens/{id}` takes.
