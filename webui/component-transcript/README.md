# mochiba-webui-component-transcript

Session conversation timeline rendering user messages, assistant markdown, thinking summaries, tool runs, plans, and copy actions.

- Exports `Transcript`.
- Hydrates events and messages over paginated REST, then streams incremental SSE deltas with REST fallback polling.
- Memoizes turn grouping, virtualizes conversations above 30 turns with scroll-anchor compensation and load-earlier / jump-to-latest controls, and collapses consecutive tool calls into bounded `ToolGroup` views with 16 KiB output previews.
