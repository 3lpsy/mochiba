# mochiba-extractors

Protected API handlers take an `Actor`. It authenticates the bearer token when
an Authorization header is present. With no such header, it authenticates the
Gatehouse session cookie. Browser-only handlers take a `BrowserActor`, which
always requires the cookie.

The browser helpers check the configured origin and the session's CSRF token.
The API router applies these checks to cookie-authenticated writes.
