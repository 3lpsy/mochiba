# Private files

The ownership and mode checks the server applies to key material on disk, and
`FileRefusal`, the error that names the path and the check that refused it.

`ensure_private` accepts a directory or a regular file only when no group or
other permission bit is set and the server's own user owns it; a file must also
have exactly one hard link. A refusal carries the path, the offending mode bits,
the two user ids or the link count, never file contents.

Callers: `mochiba-identity` (the authority directory, lock and bundle) and
`mochiba-vault` (the master key and its directory). Both put the refusal in
their own error so a failed start can log it.
