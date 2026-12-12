# mochiba-server-tests

Tests control-plane operations that cross crate boundaries. The suite exercises HTTP authorization, machine enrollment and gRPC streaming, session recovery, workflow scheduling and workspace access against isolated stores.

Run the suite with `just _cargo nextest run --locked -p mochiba-server-tests`. Resource-specific unit tests live with their implementation. HTTP middleware tests live in [router](../router).
