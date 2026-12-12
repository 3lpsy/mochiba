# mochiba-removal

Deletes declarative records an administrator manages: providers, provider accounts, profiles,
credentials and teams. Each delete checks the revision and refuses while another record or a
live session names the target; the reference rules live in `src/references.rs`.

Callers: the `DELETE` handlers in `mochiba-handlers`.
