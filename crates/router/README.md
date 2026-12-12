# mochiba-router

`router` composes the API route groups, applies the request body limit and
browser write protection, and installs response cache headers, request logging
and tracing.

`router_with_public` also serves a prebuilt web UI. Unknown API paths return
404 and UI asset requests revalidate against the running build. `editor_router`
builds the dedicated editor listener and requires configured editor and browser
origins.
