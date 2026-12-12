# mochiba-server

Starts the Gatehouse control plane. The `gatehouse server run` command passes listener addresses, TLS files, storage settings and identity configuration to `serve`.

- `serve` opens the store, configures the identity providers and binds the API, editor and machine listeners.
- While credentials an earlier version sealed remain, the start copies a SQLite database to `backups/gatehouse-pre-0.6.0.db` once, then reseals them (`reseal.rs`); a failed copy stops the start before any reseal.
- A step that stops the start logs `server start failed` with the step and its cause before `serve` returns.
- `run_background` starts the worker controller and session schedulers for both the server command and local development mode.
- On shutdown the listeners stop accepting work and the server drains the active tasks.

HTTP entry points live in [routes](../routes). [Router](../router) applies the HTTP middleware and [gateway](../gateway) owns the machine gRPC stream.

The [server integration tests](../server-tests) exercise the composed services.
