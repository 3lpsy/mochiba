# Terminal history

A bounded replay buffer for one PTY. Sequence cursors belong to readers. Reading one pane leaves history available to other tabs, including a browser reconnecting from sequence zero. Reads report truncation and paginate large output.
