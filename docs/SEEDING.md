# Seeding a deployment

`gatehouse server run --seed-file PATH` (or `GATEHOUSE_SEED_FILE`) applies a TOML file of
records at every start, after migrations and bootstrap and before the listeners open. A
deployment states its first profile, provider, credential, account and the administrator's
sign-in identity in that file, and needs no API call to become usable.

## Rules

- The seed acts as the bootstrap administrator, the account `--bootstrap-actor` names. Each
  record goes through the function its administrator route calls, so validation and
  authorization are those of the API. Seeding adds no HTTP route.
- A record that is absent is created. One that matches is left alone, and its revision does not
  move. One that differs is updated at its current revision.
- A change the product forbids stops startup with a message that names the record. A provider's
  kind and endpoints cannot change once an account or credential references it, and an identity
  linked to another user is never moved.
- An invalid file, an unknown key or an unreadable value file stops startup. The server reads
  the seed file and every file it names before the first write.
- Removing a record from the file removes nothing from the server. Disable it instead
  (`enabled = false`, `is_active = false`), or use the API.
- If the bootstrap administrator is disabled or loses its administrator right, startup fails
  until `--seed-file` is removed. The seed never restores rights.
- Secret values never appear in the file. A credential and an API token name a `value_file`. Whoever can write
  the seed file or those files can act as the administrator, so protect them like the bootstrap
  token.

Records apply in this order: profiles, users, providers, credentials, accounts, API tokens,
then the OIDC link. The file is at most 1 MiB and holds at most 64 records of each kind. Paths are absolute. One
trailing newline is dropped from `value_file` and `subject_file` contents.

## Format

Every table is optional and unknown keys are rejected.

### `[oidc_link]`

Links one OIDC identity to the bootstrap administrator, so an OIDC-only server
(`--local-login false`) has a working sign-in on first start.

| Key | Meaning |
| --- | --- |
| `issuer` | The HTTPS issuer exactly as the ID token's `iss` states it. |
| `subject` | The identity's `sub`. |
| `subject_file` | A file holding the `sub`, in place of `subject`. |

Set exactly one of `subject` and `subject_file`. Email never links an account and no claim
grants administrator rights.

### `[[profiles]]`

The `value` of `PUT /api/v1/profiles/{id}`. `id` is a UUIDv7 (`gatehouse new-id`). Write
`runtime = {}` for the default runtime constraints.

### `[[providers]]`

The `value` of `PUT /api/v1/providers/{id}`: `id`, `label`, `kind`, `enabled`, `models` and
optional `endpoints` of `{ protocol, url }`. Protocols are `anthropic_messages`,
`open_ai_responses` and `open_ai_chat_completions`. Write model ids without a provider prefix,
since the server stores them that way. Each harness gets the `url` as its client's base URL.
Codex appends `/responses`, OpenCode's OpenAI-compatible client appends `/chat/completions`
and Claude Code appends `/v1/messages`. OpenCode uses the first endpoint listed, so list the one
it should speak first. [Providers](PROVIDERS.md) has the kinds.

### `[[credentials]]`

A server-owned AI credential.

| Key | Meaning |
| --- | --- |
| `id`, `label` | The credential's name (letters, digits, `_`, `-`) and display label. |
| `value_file` | The file holding the secret value. |
| `ai` | `{ provider_id, kind }` with kind `api_key`, `claude_subscription`, `codex_subscription` or `open_code_zen`. |
| `is_active` | Defaults to `true`. |
| `allowed_profiles` | Profile ids that may use it. |
| `allowed_harnesses` | Harnesses that may receive it. |
| `allowed_environment_names` | The key variables of the provider's protocols, such as `ANTHROPIC_API_KEY` and `OPENAI_API_KEY`. |
| `allowed_deliveries` | `{ purpose, recipient }`. An API key uses `harness_environment` and `provider`. |
| `grants` | Use grants, each `{ subject = { type = "user" or "team", id }, is_active, expires_at_unix_seconds }` with the expiry optional. |

A value file whose content has not changed leaves the credential's version alone. A new value
or policy writes the next version, as `PUT /api/v1/credentials/{id}` does. Grants in the file are
added or updated, and grants made elsewhere stay.

### `[[accounts]]`

A server-owned provider account: `id`, `label`, `provider_id`, `credential_id`,
`allowed_profiles` and `enabled` (default `true`). Every profile listed must also be in the
credential's `allowed_profiles` and enable a harness the provider supports. An account needs
at least one profile. A credential may list none, and then no session can use it until a later
seed adds one.

### `[[users]]`

A password-less service account for a machine client such as a Terraform provider. It signs in
only with a seeded token.

| Key | Meaning |
| --- | --- |
| `id` | A UUIDv7 (`gatehouse new-id`). It may not be the bootstrap administrator. |
| `username` | Letters, digits, `_` and `-`. It never changes once created. |
| `is_admin` | Defaults to `false`. |
| `profiles`, `targets` | Profile ids and execution-target grants, as in a user's `principal`. Default empty. |
| `enabled` | Defaults to `true`. `false` disables the account and refuses its tokens. |

A user that is absent is created, one that matches is left alone, and one that differs is
updated, as `PUT /api/v1/users/{id}` does. A taken or changed username stops startup.

### `[[api_tokens]]`

A non-expiring API token for a user declared in `[[users]]` of the same file.

| Key | Meaning |
| --- | --- |
| `user_id` | The declared user. A token for any other user stops startup. |
| `label` | Names the token among the user's seeded tokens. Defaults to `default`. |
| `value_file` | The file holding the secret, 32 to 256 characters. |

- The token is stored by digest like every other token and carries the user's current rights.
  It is listed in the user's `GET /api/v1/tokens` with `is_service: true` and
  `expires_at: null`, and `DELETE /api/v1/tokens/{id}` revokes it.
- The seed owns one token per `user_id` and `label`. While the file's value is unchanged the
  seed leaves that token alone, so a token revoked through the API stays revoked across
  restarts. Write a new value to replace it.
- A new value creates a new token and revokes the one the same declaration created before, in
  one write, so the old secret stops working.
- A value that ever belonged to another token, a revoked one included, stops startup: a revoked
  secret never returns.
- A password change for the user advances its authentication epoch, which ends the token; write
  a new value to issue another.
- Tokens issued with a service token over `POST /api/v1/tokens` keep the 31-day limit.

## Example

A gateway that speaks the Anthropic and OpenAI protocols, one profile, one key and the
administrator's identity. The administrator id is the value passed as `--bootstrap-actor`.

```toml
[oidc_link]
issuer = "https://id.example.invalid"
subject_file = "/run/secrets/administrator-subject"

[[profiles]]
id = "019b0000-0000-7000-8000-000000000001"
name = "default"
harnesses = ["claude", "codex", "open_code"]
workspace_roots = ["/workspace"]
execution = { type = "firemage" }
runtime = {}
enabled = true
max_sessions = 4
allowed_actions = ["start", "observe", "send_input", "respond_approval", "interrupt", "terminate"]
approval_policies = ["on_request"]

[[providers]]
id = "gateway"
label = "Model gateway"
kind = "open_ai_api"
enabled = true
models = [{ id = "example-model", label = "Example model" }]
endpoints = [
  { protocol = "open_ai_chat_completions", url = "https://models.example.invalid/v1" },
  { protocol = "open_ai_responses", url = "https://models.example.invalid/v1" },
  { protocol = "anthropic_messages", url = "https://models.example.invalid" },
]

[[credentials]]
id = "gateway-key"
label = "Model gateway key"
value_file = "/run/secrets/gateway-key"
ai = { provider_id = "gateway", kind = "api_key" }
allowed_profiles = ["019b0000-0000-7000-8000-000000000001"]
allowed_harnesses = ["claude", "codex", "open_code"]
allowed_environment_names = ["ANTHROPIC_API_KEY", "OPENAI_API_KEY"]
allowed_deliveries = [{ purpose = "harness_environment", recipient = "provider" }]
grants = [
  { subject = { type = "user", id = "019b0000-0000-7000-8000-0000000000aa" }, is_active = true },
]

[[users]]
id = "019b0000-0000-7000-8000-0000000000cc"
username = "terraform"
is_admin = true

[[api_tokens]]
user_id = "019b0000-0000-7000-8000-0000000000cc"
value_file = "/run/secrets/terraform-token"

[[accounts]]
id = "gateway"
label = "Model gateway"
provider_id = "gateway"
credential_id = "gateway-key"
allowed_profiles = ["019b0000-0000-7000-8000-000000000001"]
```
