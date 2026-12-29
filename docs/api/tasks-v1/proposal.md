# A task that a chat suggests

Part of [tasks](../tasks-v1.md). A person can say in a chat what should happen later. The chat's agent then calls the tool `propose_task`, and the person's app shows a card that opens the form for a task, filled in.

**It makes no task.** Only the person saves one, and their device signs [its monthly limit](../config/people/key-pledges-unattended.md).

| Member | Says |
|---|---|
| `name` | what to call the task; may be missing |
| `prompt` | what to do each time, at most 16 KiB |
| `newChat` | whether each run is a chat of its own; `true` unless the agent says otherwise |
| `triggers` | one to ten, written as a task's own |

Some things are left to the person:

- **The agent, the model and the tools:** the app takes those of the chat, and the person may change them.
- **`zone` of a `cron` trigger:** missing, it is the zone of the person's device.
- **The public key of a `call` trigger:** the person uploads it.
- **`repository` of a `github` trigger:** missing, the person picks it.

**Who may:** the agent that the chat is addressed to, in a chat of one person, where `keyPledges.tasks` is on. A chat of a shared project has no such tool.

**Checked:** a time, a zone, a repository or an event that a task refuses is refused here too, and the agent is told what to change. The same suggestion, said twice in one run, is one card.

**On the stream:** the activity [`vymalo.task-proposal`](../agui/schemas/activities.md). In the log: the event `task_proposal`, whole. A build before it can't read the event, so turn `keyPledges.tasks` on only when every replica knows it.
