# mochiba-orch-jsonl

Bounded newline-delimited JSON framing for the stdio harnesses. `mochiba-orch-claude` and `mochiba-orch-codex`
use it.

- `LineDecoder::new(max_line_bytes)` splits pushed chunks into complete lines, drops empty lines
  and a trailing `\r`, and fails with `FrameError::TooLarge` once a line or the buffer passes the
  limit. It does not parse JSON.
- `ensure_finished` fails if a nonblank partial line remains at the end of the stream.
- `encode_json_line` serializes a value, enforces the limit and appends `\n`.
