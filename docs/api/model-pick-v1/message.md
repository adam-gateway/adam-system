# Model pick (v1): the message and refusals

Part of [A2A extension: model pick (v1)](../model-pick-v1.md).

## The message and the client

The URI goes in `A2A-Extensions` and `message.extensions`, and `message.metadata[URI] = {"model": "<id>"}`. A message that picks nothing activates nothing.

A message sent while its person is away adds `"confirmed": true`. That is a message of a schedule, a task or a GitHub event. The person chose the model before, so the agent tells them about a switch and does not wait for a yes. It confirms the model alone, never a tool call. Only the orchestrator sets it; no client can. An agent that does not know the member ignores it.

A client sends `forwardedProps["vymalo.model"]` and `["vymalo.reasoningEffort"]` on an AG-UI run. `PATCH /api/threads/{id}` takes `model` and `reasoningEffort` as the thread's default; `null` clears an axis, an absent member leaves it. **The message wins, then the thread, then the agent's own default.**

## Refusals

| Case | Answer |
|---|---|
| The live card lists no `model-pick/v1`, or the id is not in `choices` (but see [a person's own model](own.md)) | `422 model_not_offered`, `offered: [ids]` (empty when not listed); nothing written |
| The effort is not in the card's `reasoning/v1` `efforts`, or the card lists none | `422 reasoning_not_offered`, `offered: [levels]` |
| The card lacks `reasoning/v1`, so a level cannot be delivered | `422 reasoning_not_offered`, `offered: []` |
| The card cannot be read | `503` with `Retry-After`; nothing written |
| The agent answers `InvalidParams`, or its card no longer offers the pick at the send | Undelivered (`AgentError::Unsupported`, never retried) with the agent's reason; never sent without the pick |
