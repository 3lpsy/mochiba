# Orchestrator control protocol

This crate supplies the outbound client and daemon reconciler. Gatehouse must
implement `proto/control.proto`; `mochiba-server` supplies that service.
The `mochiba-orch daemon` command uses a provisioned client certificate and
restricts assignments through the configured local orchestrator policy.

`Enroll` uses server-authenticated TLS, a one-use bootstrap token, and a CSR.
The server must bind the CSR to the token's deployment/profile, authorize approval,
and consume the token atomically. Pending approval returns an enrollment ID.
`mochiba-orch enroll --endpoint https://HOST:PORT --server-ca CA.pem
--bootstrap-token-file TOKEN --machine-name NAME --identity-dir DIRECTORY` polls
approval with a bounded timeout. A retry reuses its persisted key and CSR. The
bootstrap token file must be private and is retained; tokens are never saved in
the identity store. The client generates the private key locally and never transmits it.
The issued chain, key match, validity and exact machine/profile SAN are verified
before atomic installation into a locked, private identity directory. `Connect` requires mTLS,
and the server must bind its machine identity to the Hello orchestrator ID.

`Frame.protocol_version` is 1. Ordinary JSON frames carry `ClientMessage` and `ServerMessage`.
Workspace archives above 640 KiB compressed use a checkpoint header and ordered
data frames on the same authenticated stream. Only a complete archive whose
length and SHA-256 match the header can produce an event or restore assignment.
Frames are limited to 2 MiB. The checked-in Prost bindings in `src/grpc/messages.rs`
match the protobuf field tags; the client invokes the fully-qualified RPC paths
without a build-time protoc dependency. When changing the proto, regenerate
bindings with `prost-build` 0.14 and review field/tag parity. Existing v1 tags are
immutable. JSON envelopes must also preserve backwards compatibility.

The client sends Hello before waiting for stream headers. Assignment sequences
are contiguous, beginning at 1 for a new spool namespace. Hello includes a fresh
`runtime_epoch` for each process run, retained across reconnects within that run. Every Start and Command
has an expiry. Gatehouse should replay from the Hello assignment cursor when a
connection drops. Identical recent sequences return their previous result;
changed payloads, gaps, and replays older than the 256-entry receipt cache fail
closed. SessionManager also checks command/session idempotency and authorization.
Credential references require an explicitly configured broker and are bound to
the connected orchestrator; `daemon --identity-dir DIRECTORY` configures the authenticated remote broker.
This mode renews certificates five minutes before expiry and reconnects the control
stream. Renewal and credential redemption share a gate so broker calls reload
only the installed current identity. Explicit TLS-file mode does not auto-renew.
`Renew` accepts a CSR over mTLS; `Redeem` accepts scoped lease metadata over mTLS
and returns a bounded UTF-8 secret. Secret responses are redacted and zeroized.
The server retains a bounded renewal receipt for exact old-certificate/CSR retries.
The client retries transient response loss while its prior certificate is valid.
Failure beyond that validity or the receipt window requires operator re-enrollment.
Runtime reattachment is not part of certificate renewal.

Event sequences are independent of assignment sequences. Gatehouse acknowledges
the highest contiguous event sequence after storing it and deduplicates replayed
events. The daemon keeps a bounded journal under its private `data_dir/control`
directory. It holds an exclusive controller lock and binds the snapshot to the
orchestrator ID, profile ID, and control endpoint. Existing files must belong to
the controller user and deny group/other access; symlinks and hardlinks are
rejected. This private-path implementation requires Unix permissions.

Every event reaches an atomically replaced, fsynced snapshot before transmission.
Acknowledgments and assignment receipts are persisted with the same rules. Both
the snapshot and its directory are synced. Count and encoded-byte limits bound
pending events; malformed snapshots, identity changes, and write failures stop
startup or processing. Snapshots contain public event envelopes and assignment
fingerprints, never broker values, enrollment tokens, or private keys. Agent
output may itself include sensitive text, so the journal remains private data.

Restart replays committed unacknowledged events and keeps sequence cursors. It
does not reattach to processes, recover in-flight harness sessions, or recreate
those sessions. A changed `runtime_epoch` tells Gatehouse that runtime state needs
reconciliation. Before dispatch, an assignment intent is persisted. If the process
crashes before the completion receipt, recovery advances that sequence with an
unconfirmed result (`is_success: false`) instead of executing it again. That result
does not prove that the original side effect never occurred. Gatehouse must
reconcile the old runtime and issue explicitly authorized new work when needed.
Events still inside harness/reader buffers before journal commit are outside this
replay guarantee. Usage records use the SessionManager journal before exposure.

Transient connection errors reconnect after a configured delay. Authentication,
protocol, and buffer-limit failures stop the loop and its sessions. Drain and
local shutdown also stop sessions. Assignment failures return a boolean result
without forwarding provider or broker error text. Tests use scripted connections
and a localhost tonic server with freshly generated test certificates; they do
not contact Gatehouse or a live harness.
