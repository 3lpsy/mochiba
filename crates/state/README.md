# mochiba-state

Holds the shared store, identity authority and live connection state for Gatehouse requests and background tasks. Cloning Gatehouse shares the mutation lock, change notifications, bounded SSE `StreamHub` and permits, terminal buffers and worker registry.
