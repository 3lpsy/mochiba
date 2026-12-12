# mochiba-orch-firemage

Executes harnesses under the orchestrator's unprivileged identity inside a managed Firemage guest. Startup checks the Firemage boot seed, egress CA and guest gateway listener. Each harness receives the guest proxy and CA through an explicit environment allowlist.

The guest runtime uses the process supervisor for stdin, output, inspection and termination. It reports process execution as its per-session capability. Worker VM creation and deletion belong to [mochiba-deployer-firemage](../deployer-firemage).
