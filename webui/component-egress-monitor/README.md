# mochiba-webui-component-egress-monitor

Shared Dioxus live egress monitor workbench used in both the session `Network` tab and the global
Settings -> Networking -> `Monitor` view.

- Streams `EgressTrafficEvent` updates over SSE with pause/freeze, debounced filters, live verdict
  counters, and one-click rule promotion (`Allow`, `Deny`, or `Bind Credential`).
