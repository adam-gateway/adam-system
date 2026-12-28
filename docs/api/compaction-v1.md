# A2A extension: compaction (v1)

- **URI:** `https://agents.vymalo.com/a2a/extensions/compaction/v1`
- **Status:** ✅ built · built on both sides. No app sends it yet.
- **Decided in:** [ADR 0153](../architecture/09-architecture-decisions.md), [ADR 0008](../architecture/09-architecture-decisions.md).
- **Defined by:** adam-rs. **Used by:** agents that summarise a long chat.

An agent replaces the older part of a long chat with a summary. This extension says **when**, for one chat.

## The card

```json
{"uri": "https://agents.vymalo.com/a2a/extensions/compaction/v1",
 "required": false,
 "params": {"when": ["early", "normal", "late"], "default": "normal"}}
```

`default` is the agent's own point. A card that lacks one of the three words, or has another `default`, offers nothing.

## The message

`metadata` holds `{"when": "early"}` under the URI, and the URI is activated. `default` gives the chat back to the agent's own point. The agent keeps the last word it was told, so the orchestrator sends one with every message.

It is a **hint**. An agent that does not list the extension gets the plain message.

| Message | Carries it |
|---|---|
| a person's message, an answer, a rework | yes |
| the message to an asked agent or a team member | yes, the same word |
| a steer, a child session, the verifier | no |

## Where a person sets it

- **Per chat:** `patchThread` with `compaction`. `getThread` says it when it is set. It wins, from the next message on.
- **Per cloud agent:** [`compaction` and `compactionKeep`](config/platform/cloud-agents.md#when-long-chats-are-summarised) of the form.
- `listAgents` gives `compaction`, the agent's own point, only for an agent that lists the extension.

No event of the thread records the setting.
