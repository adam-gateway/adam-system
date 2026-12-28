# retention: the copies agents keep

An agent keeps its own copy of a conversation. With this key on, deleting a chat also has each agent erase that copy ([ADR 0144](../../../architecture/09-architecture-decisions.md)).

| Key | Type, default |
|---|---|
| `retention.agentCopies` | boolean, `false`. Off: no row is written and no agent is asked |

It counts for every way a chat goes: its owner deletes it, it goes by age, it is temporary, or [the account is erased](../account/account-erase.md). It covers the chat's agent, its team, the agents it asked, its verifier and its child sessions.

**The person waits for no agent.** The delete writes one row per agent and conversation, with ids and the owner and no words. A sweep then asks each agent, in the owner's name, over `context-erase/v1`. A sleeping agent is woken; a deleted one is never made again.

| The agent | What happens |
|---|---|
| says that it erased | the row goes |
| is down or busy | asked again after 5 minutes, then twice as long each time, at most a day, without end |
| does not offer it, refuses it or is gone | asked once a day; 90 days after the delete the row goes, with a warning in the log |

**It does not reach:**

- chats deleted while it was off, and what asked agents and verifiers kept while it was off;
- what an agent remembers or has scheduled, and the files in its workspace;
- the model provider and backups;
- an agent on `transport: local`, which offers no such call.

Turn it on only when the agents offer `context-erase/v1` (adam-rs: `A2A_CONTEXT_ERASE=true`). What is erased does not come back. Turned off again, the rows stay and are taken up when it is on. Counts: `agent_copies_total` and `agent_copies_pending` in [the metrics](../../metrics/threads.md).
