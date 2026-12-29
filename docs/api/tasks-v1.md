# A person's tasks (v1)

- **Status:** ⚠️ partial · built in the orchestrator, off by default (`keyPledges.tasks`), with no screen in this repository.
- **Covers:** `listTasks`, `createTask`, `getTask`, `updateTask`, `deleteTask`, `runTask` (`/api/tasks`), and `POST /webhooks/tasks/{task}/{trigger}`.

A task is work a person hands to an agent for later: the words, the agent, the model, the thinking and the tools, and a list of up to ten triggers. Each run is a chat of the person's.

| Trigger | Starts a run |
|---|---|
| `cron` | at the times of a five-field expression, in a zone |
| `call` | when a program of the person's sends [a signed request](tasks-v1/call.md) |
| `github` | on [an event of a repository](tasks-v1/github.md) |

A person also starts a run by hand (`runTask`).

- **Whose:** its owner's alone, as [a schedule](schedules-v1.md) is. An API key makes, changes and runs none: 403 `key_forbidden`.
- **Who pays:** the person, who [signs a monthly limit](config/people/key-pledges-unattended.md) for the task's `limitKey` first. One limit covers all its triggers. A changed task has another `limitKey`, so it is signed for again.
- **Which chat:** a new one for each run (`newChat`), or one for all. With one for all, a change of the agent or the tools starts another.
- **The clock** is that of schedules: [when it fires](schedules-v1/when-it-fires.md), [stopping](schedules-v1/stopping.md).
- **Schedules made before** are in `listTasks` too, and `updateTask` turns one into a task. `listSchedules` leaves tasks out.

More: [a task that a chat suggests](tasks-v1/proposal.md), [refusals](tasks-v1/refusals.md), [a signed call](tasks-v1/call.md), [the reference](reference/tasks.md).
