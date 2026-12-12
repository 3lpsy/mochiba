# mochiba-orch-assets

Installs a session's resolved assets (instructions, skills, commands, plugins and the other kinds)
into its private home or its workspace. `mochiba-orch-core` calls it at session start.

- `AssetMaterializer::materialize_for` moves `Harness` placements into that harness's skill
  directory in the home (`resolve_harness_skills`), then calls `materialize`.
- `materialize` checks every `ResolvedAsset`, its SHA-256 included, and rejects duplicate targets
  and collections over `MAX_ASSET_COLLECTION_BYTES` before writing anything. Writes go through
  `orch_filesystem::AssetRoot`, which rejects links and mount crossings and never replaces an
  existing file. Nonempty installs require Linux.
- `ensure_home_identity` chowns a fresh session home tree to the session UID and GID.
- `cleanup_workspace` deletes nothing, because another writer may have replaced those files.
- `fetch_and_verify`, `fetch_and_materialize` and `fetch_and_materialize_with_inline` redeem
  `AssetFetch` leases (deduplicated per unique lease within a launch), fetch through an
  `AssetSource` (wired via `RemoteAssetSourceFactory` over mTLS `RemoteAssetBlob`), verify every
  SHA-256 digest and install inline and remote assets (`manual` pinned and `on_attach` refreshed)
  atomically through `materialize_for` with the scope's harness. Unapproved plugins are rejected.
