# mochiba-workspace

Workspace definitions, independent of file storage. A `Workspace` names its owner, allowed
profiles, user and team access, a `WorkspaceSource` (empty, Git or a local directory), its
`Durability`, a `PlacementPolicy` and a `TransferPolicy`. A `WorkspacePlacement` is one physical
copy or mount; sharing a definition never implies shared bytes.

- `ensure_valid` checks IDs, labels, set sizes, Git URLs and references, and local paths. A local
  directory must be `Borrowed` and placed on its own machine; other sources cannot be `Borrowed`.
- `git_credential_recipient` returns the `git:<SHA-256>` recipient of the canonical repository URL.
- `TransferPolicy::default` skips `.git/`, `node_modules/` and `target/`, honors `.gitignore`, and
  allows 64 MiB per file and 1 GiB per snapshot.

Users are `mochiba-server`, `mochiba-webui-api` and `mochiba-webui-page-settings`. Validation is
structural only; the server authorizes access.
