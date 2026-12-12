# Accounts

Gatehouse uses this crate to authenticate local users and manage API tokens,
passwords, linked OIDC identities and account preferences. Import methods on
`Gatehouse` from `mochiba_accounts::prelude`.

A token's permissions are limited by the account's current grants. Password
changes advance the account's authentication epoch and invalidate older tokens.
An OIDC login requires an administrator to link the issuer and subject to an
enabled account.
