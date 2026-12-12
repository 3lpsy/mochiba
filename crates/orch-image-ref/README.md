# mochiba-orch-image-ref

`ensure_digest_pinned` accepts a container image reference only when it carries exactly one
`@sha256:` digest of 64 lowercase hex characters. The first name segment may be a `host:port`
registry and the name may keep a tag. Segments are lowercase alphanumerics with `.`, `_` or `-`,
and the whole reference is at most 512 bytes.

`mochiba-orch-runtime` (`LaunchSpec::ensure_valid`), `mochiba-orch-config` and `mochiba-wire` all call it, so
every image check applies the same rule. Failures are `ImageReferenceError::InvalidName`,
`MissingDigest` or `InvalidDigest`.
