# Thread search

Reads the authenticated owner's user messages and assistant turns in stable cursor
order. SQLite and PostgreSQL assemble assistant text in event order, including
existing sessions recorded before search was available. Results contain short
excerpts. Tool output and private reasoning are excluded.

Turn admission uses the same indexed session ranges to find messages awaiting completion or an explicit rejection. The scheduler can check a long-running thread without downloading its transcript.
