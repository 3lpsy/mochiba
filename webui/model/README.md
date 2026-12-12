# mochiba-webui-model

Browser state transitions with no renderer or network code, so they test natively.

- `EventTimeline` holds one session's `EventEnvelope`s. `ingest` validates a whole page first and
  appends only contiguous sequences; another session's events, a conflicting replay, a gap or more
  than 20,000 events fail and keep the last good cursor (`after`).
- `Draft` tracks a message and up to two PNG, JPEG or WebP images of at most 10 MiB, their uploads
  and one pending send. A failed send keeps the draft; a stale upload or acknowledgement is refused.
- `ModelSelection` allows one pending model change, checked against the harness and image support.

`mochiba-webui-app` uses `EventTimeline` in its transcript. `Draft` and `ModelSelection` have no
caller outside this crate's tests yet.
