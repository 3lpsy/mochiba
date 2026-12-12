# mochiba-deployer-boat

Thin native `boat.dev` microVM provisioner for on-demand Gatehouse orchestrators (`Backend` implementation for `BoatDeployConfig`).

## Responsibilities

- Provisions one ephemeral `boat.dev` microVM sandbox per lease over HTTPS with strict redirect refusal, optional pinned custom CA bundles (`ca_file`), and request-time private `token_file` reading for zero-restart token rotation.
- Aligns sandbox `ttlSeconds` with the Gatehouse lease lifetime, polls readiness under a strict deadline, and executes a POSIX `/bin/sh` bootstrap invoking a pre-installed `gatehouse_bin` with zero remote install scripts and single-use token cleanup.
- Immediately rolls back (`stop` + `DELETE`) on startup or bootstrap failure, confirms sandbox removal on idempotent `destroy`, and paginates `list_managed` for orphan reconciliation under zero-secret Tier 2 Gatehouse egress tunneling.

See [on-demand orchestrators](../../docs/WORKER-TEMPLATES.md#boatdev).
