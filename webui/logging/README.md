# Browser logging

The application initializes this crate before Dioxus. One subscriber writes local console logs
and forwards ERROR callsite metadata to the runtime-gated browser RUM bridge. Messages, bodies,
credentials and event fields never enter that bridge. The panic hook preserves local diagnostics;
an uncaught Wasm abort may also create an independent SDK runtime error. Session replay stays off.
