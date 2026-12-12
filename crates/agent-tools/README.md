# mochiba-agent-tools

High-level MCP agent tool executor and management orchestration for Gatehouse.

Implements all 7 `mochiba_*` agent tools (`mochiba_list_sessions`, `mochiba_read_session`,
`mochiba_read_session_files`, `mochiba_send_session_message`, `mochiba_launch_session`,
`mochiba_launch_orchestrator_session`, and `mochiba_stop_session`) on top of
`mochiba-agent-tools-store`, `mochiba-sessions`, `mochiba-conversations`, `mochiba-workers`,
`mochiba-filesystem`, `mochiba-session-commands`, `mochiba-followups`, and `mochiba-providers`.
