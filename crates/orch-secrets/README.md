# mochiba-orch-secrets

Credential authorization and delivery at the launch boundary. Sessions hold `CredentialLease`
references, never values, and every redemption checks current authority again.

- `authorize` matches a lease to its actor, session, orchestrator, profile, harness, credential
  version and delivery, then requires an active user or team grant. Empty allowlists deny.
- `AuthorizedCredentialBroker` pairs a `CredentialAuthority` (current policy and facts) with a
  `CredentialSource` (the value).
- `SessionSecrets` validates a session's leases. `CredentialBackend` wraps any backend and redeems
  them at `spawn` as secret environment variables or one native auth file. Name clashes, and API
  key, base URL or config-directory variables next to an auth file, fail.
- `RegistryCredentials` writes a temporary 0600 engine `config.json` for one registry pull.
- Used by `mochiba-orch-core`, `mochiba-orch-control`, `mochiba-orch-assets`, the container backends, `mochiba-orch`
  and `mochiba-vault`.
