# mochiba-orch-opencode-wire

Bounded contracts for the OpenCode server's HTTP and SSE API. `mochiba-orch-opencode` is its only user.

- Response decoders: `HealthResponse` (must report healthy), `ProviderSession`,
  `SessionStatusSnapshot` and `OpenApiDocument`. The document must be OpenAPI 3 and list every
  route the driver calls; it also reports whether session permission updates are supported.
- `OpenCodeEvent::decode` reads one SSE event into `EventData`: part deltas and updates, status,
  idle, errors, and permission and question requests. Other event types become `EventData::Other`.
- Request bodies: `CreateSessionRequest`, `PromptRequest` with `ModelRef`, `PermissionReply` and
  `QuestionReply`.
- Public limits: 1 MiB for HTTP and schema bodies and 512 KiB per SSE event.
