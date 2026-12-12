# External secret providers

Set `MOCHIBA_SECRET_PROVIDERS` to a local TOML file when starting the server.
Install the vendor CLI and grant its machine account read access to the required
fields. The gateway reads the token file on each lookup, so replacing its contents
takes effect without a restart. Keep the configuration and executables writable
only by the operator, and the token files readable only by the gateway.

```toml
[sources.registry]
provider = "vault"
executable = "/usr/bin/vault"
token_file = "/run/secrets/vault-reader"
address = "https://vault.example.org"
mount = "secret"
path = "registry/production"
field = "token"

[sources.releases]
provider = "one_password"
executable = "/usr/bin/op"
token_file = "/run/secrets/op-service-account"
reference = "op://Releases/Package registry/token"

[sources.build]
provider = "bitwarden"
executable = "/usr/bin/bws"
token_file = "/run/secrets/bws-access-token"
server = "https://vault.bitwarden.com"
secret_id = "b5abdbe9-4a00-45eb-841e-981d52aaf617"
```

Use the HTTPS base URL of your own Bitwarden Secrets Manager installation for
a self-hosted secret. In **Settings → Secrets** or **Settings → AI credentials**,
create a shareable credential and select its source by name. An administrator can
also change an existing shareable credential's source when replacing its value. The gateway reads the current value after it
checks the session, owner, profile, recipient and grants. An unavailable source
fails delivery. Signed-in users and the settings API never receive its value.
Repository and subscription credentials use the same JSON value shape as their
encrypted-value counterparts.

The provider commands are documented by [HashiCorp](https://developer.hashicorp.com/vault/docs/commands/kv/get),
[1Password](https://developer.1password.com/docs/cli/reference/commands/read/)
and [Bitwarden](https://bitwarden.com/help/secrets-manager-cli/).
