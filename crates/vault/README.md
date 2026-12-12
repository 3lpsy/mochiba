# mochiba-vault

Managed credentials, encrypted in the Gatehouse document store. `Vault::open` takes a `Store` and
an absolute master key path. It creates a 32-byte key if none exists and records its fingerprint,
then refuses a missing or different key. Each write wraps a fresh AES-256-GCM data key under the
master key, with the credential policy as authenticated data. `reseal_legacy_credentials` moves
rows sealed before 0.6.0 to the current binding and reports their keys as resealed, skipped or
failed. Unix only. A refused key file is `VaultError::KeyFile` with the path and the check
(`mochiba-private-files`).

- Management: `put`, `get`, `list`, `update_metadata`, `grant`, `set_active`, and teams. Personal
  credentials belong to one user; server credentials need an administrator and use grants.
- Use and cleanup: `lease` issues a reference-only `CredentialLease` of 1 to 300 seconds for a live
  session and sweeps expired leases past the grace window. `redeem` rechecks leases with
  `orch_secrets::authorize` and returns the value only to the named orchestrator. `resolve_git`
  gives Gatehouse a repository credential before a session. `sweep_expired_leases`,
  `revoke_leases_for_session`, `revoke_leases_for_actor`, and `revoke_unauthorized_leases` handle
  retention cleanup and active revocation.
- Auditing: appends metadata-only `credential_audit` records for team, credential, grant, lease,
  and session revocation events. Administrators read them through `list_audit`; raw secrets never
  enter audit records.

`mochiba-server` passes `redeem` the machine identity from the authenticated control transport.
Values come back as `SecretString`; never log or persist them. See `docs/internal/VAULT.md`.
