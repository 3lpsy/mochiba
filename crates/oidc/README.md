# mochiba-oidc

OIDC authorization-code login with S256 PKCE and verified ID tokens, on `openidconnect`.

- `OidcProvider::discover(Config)` checks the HTTPS issuer, client ID, optional secret, optional
  CA bundle (`ca_file`) and HTTPS callback, then loads provider metadata once at startup.
- `begin` returns an `Authorization`: the provider URL, the random `state` and a
  `PendingAuthorization` holding the nonce and PKCE verifier.
- `finish(code, pending)` consumes the pending flow within ten minutes, refetches the signing keys,
  exchanges the code and verifies the ID token, authorized party and access-token hash. It returns
  an `ExternalIdentity` of issuer, subject and an email only when the provider marks it verified.

All HTTP goes through one client that is HTTPS only, ignores proxies, follows no redirects, caps
bodies at 1 MiB and times out after ten seconds. `mochiba-server` owns the single-use state store
and the browser cookie check, and maps the issuer and subject pair to an existing user. Debug output
and errors never carry secrets, codes, tokens or verifiers.

A refused callback returns `OidcError::Unauthorized(Refusal)`: the reason, with a stable `code()`
for the server's log, the provider's OAuth error and the verifier's message. A provider that
cannot be reached returns `Unavailable(ProviderFailure)`.
