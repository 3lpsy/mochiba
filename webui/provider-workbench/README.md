# mochiba-webui-provider-workbench

Shared workbench context state, browser navigation, polling gates, and filesystem/worker helpers.

- Provides `PollGate`, `PendingCommands`, `Workspaces`, `OpenFile`, `Document`, `WorkspaceTab`, `PreviewViewport`, `LaunchPreferences`, `UnloadGuard`, `WorktreeRequests`, `WorkerTarget`, `session_label`, `is_phone`, `fs::request`, and `navigation`.
- Keeps feature component crates decoupled from `webui/app` and from one another.
