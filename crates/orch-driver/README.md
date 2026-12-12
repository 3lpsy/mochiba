# mochiba-orch-driver

The boundary between the session manager and the provider drivers. Used by the three drivers,
`mochiba-orch-core`, `mochiba-orch-control`, `mochiba-orch-testkit` and `mochiba-orch`.

- `HarnessDriver` probes a harness and launches it on an `ExecutionBackend`. The resulting
  `HarnessSession` accepts `HarnessCommand`s and yields normalized `HarnessEvent`s from
  `mochiba-wire`. Suspend and resume default to unsupported.
- `DriverLaunchContext::launch_spec` builds the base `LaunchSpec`. It requires the execution
  target to match the backend, maps network access and rejects `NetworkAccess::Policy`, sets
  `HOME` and `PATH`, and applies a provider endpoint. Containers get the workspace at
  `/workspace`, the home at `/home/agent` and additional directories at their own paths, all
  read-write.
- `ProbeRequest` builds a version-probe spec with a timeout of at most five minutes.
- `DriverRegistry` holds one driver per harness; registering a duplicate fails.
