# Refusals of tasks

Part of [tasks](../tasks-v1.md). Each is a problem with a `code`.

**`/api/tasks`**

| Status | `code` | When |
|---|---|---|
| 400 | `bad_request` | A body that is not the contract's |
| 403 | `key_forbidden` | An API key asks |
| 403 | `key_pledge_missing` | `runTask`: no signed limit holds for the task |
| 404 | `tasks_off` | `keyPledges.tasks` is off |
| 404 | | Not the caller's task |
| 409 | `too_many_schedules` | The person holds 50 tasks and schedules |
| 409 | `task_stopped` | `runTask`: the task is stopped |
| 409 | `task_waits` | `runTask`: something holds it now, such as the kill switch |
| 422 | `statement_required` | No limit is signed for exactly this task |
| 422 | `no_trigger`, `too_many_triggers`, `repeated_trigger`, `bad_call_key`, `bad_repository`, `github_off` | `at` is `triggers` |
| 422 | `name_too_long` | Over 120 characters, or 60 for a caller |
| 422 | [the codes of a schedule](../schedules-v1/refusals.md) | The words, the agent, a cron or a zone |

`runTask` also answers what a message of the person's would be refused with. A model is checked when a run begins, not when the task is made.

**`POST /webhooks/tasks/{task}/{trigger}`**

| Status | `code` | When |
|---|---|---|
| 400 | `not_text` | The body is not UTF-8 |
| 401 | `bad_signature` | It is not signed, too old, for another body, or by another key |
| 404 | `not_found` | No active task has this trigger |
| 408, 413 | | The body takes over 10 seconds, or is over 64 KiB |
| 409 | `call_repeated` | The same signed request came before |
| 429 | `too_many_calls` | 60 calls in the last hour |

After a good signature it also answers what `runTask` does. The call is spent then: sign a new one to try again.
