# mochiba-routes

Each resource module registers its HTTP methods, paths and typed Axum handlers
on a `Router<Gatehouse>`. The API and editor proxy have separate route groups
so the editor listener exposes only capability URLs.
