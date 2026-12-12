# mochiba-orch-usage

Usage records and internal charge estimates.

- `Journal` is the orchestrator's durable usage spool; `mochiba-orch-core` keeps it at
  `.control/usage.json` under the session home root. An exclusive `.lock` file guards it, every
  append rewrites the file atomically and syncs the directory, and its size is capped between
  1 KiB and 64 MiB.
- `append` requires the actor to own the record, accepts an identical retry and rejects a changed
  or older sequence. `records` returns a session's records only to its owner.
- `delta_since` treats a first cumulative sample as a baseline, not a billable delta.
- `RateCard::calculate` prices token counts by category and leaves the charge unknown when a
  needed counter is missing. `UsageAccumulator` totals a `UsageSummary` without merging separate
  sources. `mochiba-server` uses both.
