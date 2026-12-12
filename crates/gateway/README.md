# Orchestrator gateway

`Gateway` serves the gRPC endpoint used by orchestrators for enrollment,
certificate renewal, credential redemption and the bidirectional control stream.

The stream verifies the machine certificate and checks the connection as it
delivers assignments and accepts events. Checkpoint transfers bound the number
of concurrent archives and recheck restore authorization between chunks.
