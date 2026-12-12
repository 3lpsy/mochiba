# Source control

Mochiba can work in a directory without Git. Connect a repository to use worktrees and review changes. Configure a hosting connection to push, clone, publish, or open a pull request.

## Thread worktrees

Choose **New thread worktree** from a saved Git workspace in Settings or the new-thread workspace picker. Enter a branch and an optional base. The gateway creates an owner-only scratch workspace, pins the selected profile and rechecks access to the parent for every session. The standard workspace lifecycle can retain or disable it.

The worker uses Git linked worktrees. Threads for the same user, profile, parent workspace, repository and base commit share objects. Each has its own checked-out files, HEAD and index. Git refuses a second checkout of an attached branch. Acquisition credentials never enter the object pool.

## Reviewing changes

The workbench Changes tab separates staged files from the working tree. Select a file to stage or unstage it. A commit records exactly the displayed index tree and parent commit. Another writer changing either causes a conflict. The filename summary and the prompt to ask the current agent for a message are optional. The prompt stays in the composer until the user sends it.

Compare changes by commit, branch merge-base or completed turn. Turn comparison requires workspace checkpoint capture on both sides of the turn. Older sessions without the initial snapshot cannot display their first turn's file delta. Unified and split views let a reader choose a side and line, then append a comment to the thread draft. Metadata-only and binary changes appear in the file list. Local Git commands require the local runtime identity and an authorized terminal. Checkpoint comparisons use the gateway copy.

## Dynamic Git hosting connections

Manage live database-backed Git hosting connections through the API or Settings without restarting the gateway:

- `GET /api/v1/git-connections` lists visible dynamic connections merged with read-only static `MOCHIBA_GIT_CONNECTIONS` entries.
- `GET /api/v1/git-connections/{id}` reads one connection without exposing tokens or static secret file paths.
- `PUT /api/v1/git-connections/{id}` creates or updates a dynamic connection with optimistic concurrency (`expected_revision`).
- `DELETE /api/v1/git-connections/{id}` deletes a dynamic connection (`expected_revision` query parameter or JSON body). Static entries are immutable.

Each connection is scoped to one `(actor, profile, repository)` triple and references Vault credentials (`api_credential_id`, `push_credential_id`) rather than raw tokens. Store hosting tokens in Vault under **Settings -> Secrets** using either the **Git hosting** secret type (scoped to allowed profiles and `forge:<host>` or an exact HTTPS repository URL, which is hashed automatically to `git:<sha256>`) or the **Git repository** HTTPS token secret type.

In the WebUI, open **Settings -> Git Connections** (`/settings/git-connections`) to list, create, edit, delete, or clone connections. The form auto-suggests the forge API endpoint from the repository URL for GitHub, Forgejo/Gitea, GitLab, and Bitbucket. The workbench workspace picker also offers **Clone repository** in its footer, and the Changes panel offers **Publish local repository** whenever an active session has a local Git `HEAD` without an existing forge connection.

Outbound API and Git push requests enforce HTTPS-only URLs and DNS-pinned public IP checks by default. To allow private/homelab hosts or custom ports, list allowed hostnames (or `host:port`) in `MOCHIBA_GIT_ALLOWED_HOSTS` (comma-separated) and optionally supply an extra CA bundle via `GATEHOUSE_ASSET_CA_FILE`.

## One-click clone and publish

- **Clone (`POST /api/v1/workspaces/clone`)**: Creates an idempotent Git workspace (`clone-{request_id}`) from an enabled dynamic or static Git connection, defaulting to `AcquisitionRoute::Gatehouse` and `Durability::Persistent`. Gatehouse initializes workspace artifact acquisition unconditionally so newly added DB-backed HTTPS hosts work immediately without setting `GATEHOUSE_WORKSPACE_GIT_ORIGINS` or restarting. Credentials remain on the gateway and never enter worker sandboxes.
- **Publish (`POST /api/v1/sessions/{id}/source-control/publish`)**: Exports and verifies a bounded 64 MiB bundle from the session worker first, optionally creates a new remote repository on GitHub, Forgejo, or GitLab (or pushes to an existing `kind = "git"` HTTPS repository), verifies clone URL host affinity and SSRF rules before resolving push credentials, pushes the verified bundle from the gateway, records the session-to-repository link for immediate pull-request controls, and optionally creates a reusable dynamic Git connection. Idempotency receipts are stored under `forge_publish_receipts`.

## Optional static repository connections

Set `MOCHIBA_GIT_CONNECTIONS` to a JSON array file on the gateway to define read-only static grants alongside dynamic connections. Each row grants one actor on one profile access to an exact HTTPS repository. Keep credential files private to the gateway service account. The gateway re-reads their contents per call.

```json
[{
  "kind": "github",
  "repository": "https://github.com/example/project.git",
  "api": "https://api.github.com/repos/example/project",
  "actor": "01900000-0000-7000-8000-000000000001",
  "profile": "01900000-0000-7000-8000-000000000002",
  "permissions": ["read", "open", "push", "review"],
  "api_token_file": "/run/secrets/project-api",
  "push_username": "git",
  "push_token_file": "/run/secrets/project-push"
}]
```

For GitLab, set `kind` to `gitlab` and use the project API URL ending in `/api/v4/projects/{id}`. Forgejo and Gitea use `forgejo` and `/api/v1/repos/{owner}/{repo}`. A generic HTTPS Git server uses `git` and a push grant. Host-side repository roles and branch protections still apply. Grant `merge` separately to enable merging. Assign the smallest host token scope needed for each grant.

The Changes tab lists open pull requests by page. Open a request to read its files, comment, approve, or merge the displayed head. Changed heads require a fresh review. The composer suggests real pull requests from the connected repository. Fast-forward pushes transfer a bounded 64 MiB bundle of the reviewed HEAD to the gateway. The gateway imports it into a clean bare repository, verifies the commit and introduces its credential only for the exact destination. No push credential reaches the worker or harness. The action receipt records actor, session, permission, repository, timestamps and outcome. A retry using the same request ID cannot post the action twice.

Bitbucket Cloud uses `bitbucket` with the repository endpoint under `https://api.bitbucket.org/2.0/repositories/{workspace}/{repo}`. Supply an OAuth token, or set `api_username` to the account email when the file contains an API token. The adapter compares immutable commits for file review. Bitbucket accepts approvals and merges against the current PR head, so the confirmation explicitly states that scope.

Azure DevOps uses `azure` with `https://dev.azure.com/{organization}/{project}/_apis/git/repositories/{repositoryId}` and a PAT. For a review grant, set `reviewer_id` to the Azure identity UUID of that token's user. The adapter compares source and merge-base objects, rechecks the head before voting, and passes the exact reviewed source commit when completing a PR. Azure branch policies control when votes reset.
