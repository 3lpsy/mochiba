# mochiba-orch-kubernetes

Executes Gatehouse harness sessions as restricted, digest-pinned Kubernetes / k3s pods through the core/v1 API.

## Responsibilities

- Validates cluster API settings, namespace, non-root identities, DNS configuration and digest-pinned container images before issuing API calls.
- Reads the configured ServiceAccount bearer token file on every API and attach request so projected token rotation works without restarting the orchestrator.
- Creates a hardened per-session `Pod` (non-root, read-only root filesystem, `drop: ["ALL"]`, `RuntimeDefault` seccomp, `automountServiceAccountToken: false`, bounded CPU/memory/ephemeral storage and memory-backed `/tmp`) plus an immutable per-session `Secret` when secret environment variables or native auth files are present.
- Streams stdio over the Kubernetes WebSocket attach subresource (`v5.channel.k8s.io` / `v4.channel.k8s.io`) with `/log` fallback, and tracks pod exit and endpoints.
- Deletes pods and session secrets with Kubernetes `DeleteOptions.preconditions.uid` after verifying ownership labels, and reconciles persisted `PersistedRuntimeIdentity::KubernetesPod` records safely across orchestrator restarts.
- Advertises only enforced capabilities (`ProcessExecution`, `IndependentTermination`, `ResourceLimits`) and fails closed on unverified network isolation, host bind mounts, per-pod PID limits and host identity mapping.

## Entry points

- `KubernetesBackendConfig`, `PodDnsPolicy`: typed runtime configuration and validation.
- `KubernetesBackend`: `orch_runtime::ExecutionBackend` implementation used by `crates/orch`.
