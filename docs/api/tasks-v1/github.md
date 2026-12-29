# A task that starts on a GitHub event

Part of [tasks](../tasks-v1.md). A trigger `github` names a `repository` (`owner/name`) and an `event`. The events come from [the person's GitHub Apps](../webhooks/github-apps.md): one of them must be installed on the repository. Nothing checks that when the task is made.

| `event` | Happens when | The App's event |
|---|---|---|
| `issue_opened` | somebody opens an issue | `issues` |
| `pull_request_opened` | somebody opens a pull request | `pull_request` |
| `comment` | somebody comments on either | `issue_comment` |
| `review` | somebody hands in a review | `pull_request_review` |
| `push` | somebody pushes to the default branch | `push` |
| `label` | somebody puts the label `label` on either | `issues`, `pull_request` |

**Who starts a run:** the same people as [with a mention](../webhooks/github-apps.md). For the first four, their association with the repository is one of `webhooks.githubApps.triggers`. A label and a push need rights on the repository already. A bot starts none, so two Apps cannot keep each other busy.

**What the agent gets:** the words of the task, then the repository, the number, who did it and the link, then at most 8 KiB of what they wrote, in a fence that says it is data. The chat reaches none of the person's notes.

**Once:** one event starts a task once, however many Apps bring it. Events and calls share the 60 an hour of the task. A refused run is not tried again. An event that could not be noted, because the database was away, started nothing and is worked again.

`github_off` answers a task with such a trigger where `webhooks.githubApps` is not set.
