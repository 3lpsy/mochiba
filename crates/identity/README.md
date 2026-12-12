# Machine identity

`IdentityAuthority` keeps one signing key and CA certificate in an atomic,
mode-0600 bundle under a private directory. An exclusive file lock prevents
concurrent signers using the same directory. Missing state creates a new authority;
malformed, mismatched, or expired state fails without replacement. This local
file store requires Unix permissions; a refused path is `IdentityError::File` with the path and
the check (`mochiba-private-files`). Back up the authority securely; replacing
it changes the trust root.

Enrollment CSRs prove possession of a locally generated key and request no
subject or extensions. Gatehouse supplies the machine UUID and profile binding.
Issued client certificates contain one URI SAN:
`spiffe://gatehouse/orchestrators/{uuid}/profiles/{profile}`. Lifetimes range from
one minute to seven days and cannot extend past the CA expiry.

TLS verifies possession of the client private key. Call `verify_peer` only with
the leaf certificate obtained from that authenticated TLS connection. It checks
certificate trust, expiry, client-auth usage, and the exact SAN binding. The
server must also authorize the bound profile and check the fingerprint/serial
against current revocation records. A valid certificate alone is not session
or administrative authorization.

Opaque registration and API tokens use separate prefixes and 256 bits of random
entropy. Store only their domain-separated SHA-256 hashes. Verification compares
fixed-size hashes in constant time. The server owns token expiry, scope, and
atomic one-use consumption. Private keys and token wrappers redact Debug output;
values are exposed only at storage or transport boundaries.
