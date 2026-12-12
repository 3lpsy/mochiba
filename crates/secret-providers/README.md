# Secret providers

Resolves named fields from Vault KV, 1Password or Bitwarden Secrets Manager.
The gateway loads provider connections from a local TOML file. Each alias binds
one secret to an absolute provider executable and token file. Lookup starts
the vendor CLI in a temporary home and returns a bounded, zeroizing value.
See [external secret providers](../../docs/SECRET-PROVIDERS.md) for configuration.
