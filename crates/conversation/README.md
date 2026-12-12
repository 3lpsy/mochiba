# mochiba-conversation

Types and context planning for conversations that switch between agents. A `Conversation` keeps
one active session and its earlier `ConversationChild` sessions. `SwitchRequest`, `SwitchPreview`
and `ConfirmSwitch` carry a switch to another harness, account or model.

`plan_transfer` turns `HistoryEntry` records after a child's acknowledged cursor into a
`TransferPlan`: a JSON-records context block that tells the next agent to treat the history as data,
not instructions. It counts one token per UTF-8 byte and caps the context at 48 KiB. `Recent` mode
keeps the newest entries that fit; `Full` fails with `ContextError::DoesNotFit` if any are dropped.
It rejects an out-of-bounds budget, note or archive path and an unordered history.

`mochiba-server` (its `conversations` module) owns storage, authorization and the switch itself.
`mochiba-webui-api` uses the types as request and response bodies.

Turn checkpoints identify the last included event in a session. Restoring into a
fresh session budgets earlier messages for the next prompt and retains its full
normalized history for the web client.
