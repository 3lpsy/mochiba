# mochiba-handlers

Axum handlers for accounts, machine enrollment, workspaces, workers, networking,
providers, workflows and credentials. Each handler takes the request inputs and
calls the corresponding operation with the authenticated principal.

Browser login and OIDC callbacks issue the session cookie. The editor proxy
validates the origin and the lease before opening an upstream stream.
