# mochiba-orch-filesystem

Linux workspace access for one session root. Every path resolves through `openat2` beneath a
pinned root descriptor, with no symlinks, magic links or mount crossings. `mochiba-orch-core` uses it for
session file access, and `mochiba-orch-assets` uses `AssetRoot` for asset writes.

- `LocalFilesystem::execute` validates the request, calls the caller's `FilesystemAuthorizer`
  every time and checks the session and root IDs. It serves capabilities, stat, paginated
  listing (at most 10,000 entries scanned), ranged reads, exclusive create and versioned writes.
- Protected names (`gatehouse_wire::is_protected_workspace_name`), special files and hardlinked
  files are unavailable. Reads and writes compare a dev, inode, size and time version and fail
  when it changes.
- Create is atomic through `O_TMPFILE`, or through a daemon-private staging directory on the same
  mount. Each newly created descriptor receives validated `FileOwner` ownership via `fchown`
  before publication; writes require `with_writes`, that staging directory and a file owned by
  the target UID.
- `AssetRoot` is the trusted installer handle. Keep it out of harness and UI paths.
