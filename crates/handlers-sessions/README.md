# mochiba-handlers-sessions

Axum handlers for session commands, conversation history, checkpoints, terminal
and filesystem requests, attachments, goals, follow-ups and SSE push streams
(`/api/v1/sessions/stream`, `/api/v1/sessions/{id}/stream`, and
`/api/v1/sessions/{session}/terminals/{terminal}/stream`).

The catalog and thread search filter results against the caller's access.
Usage reports read observations from the session event stream and can apply a
configured rate card.
