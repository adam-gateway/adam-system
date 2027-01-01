# Every key: cloudAgents

A person's own cloud agents ([ADR 0131](../../../architecture/09-architecture-decisions.md)): agents a person makes, lists and deletes from the app. **Absent is off**; `--print-config` prints nothing of it. The section needs a `provisioner` section (an agent is made on the platform through its URL and credentials). **No limit by default**: without `limit` the platform's own setting applies. Each mistake is exit 78 naming its key.

| Key | Meaning |
|---|---|
| `forms` | the platform's agent form of each kind a person may make. `folder` is an agent with the person's instructions, `coder` one that also runs commands ([below](#a-coder-a-person-makes)). The orchestrator sets `name`, `owner`, `account`, `suspend`, `title`, `description`, `tags`, the model's `endpoint` and `model` and the folder's `instructions.md`; a form may not hold them. A form may hold a `model` mapping with other platform settings, such as `auth: injector` (the platform refuses a keyless endpoint without it); the orchestrator merges the person's `endpoint` and `model` into it and keeps every other key. `agent.kind` must be the key's kind. **Leave `audience` out**: the orchestrator never sends one, so the platform lists a person's agent to administrators alone and its owner reaches it through the orchestrator's procedures. **Every form carries `idleTimeout`** ([ADR 0132](../../../architecture/09-architecture-decisions.md)): digits and `s`, `m` or `h` (`10m`), `1m` to `24h`, the platform's bounds for `spec.scaling.idleTimeout`; a form without it, or with another value, stops the process at start. A person's input never sets or removes it |

## A person's GitHub

**Off** while no form gives it. `forms.folder.agent.githubAccess` gives an agent that only chats the GitHub its person connected. `forms.coder.agent.githubAccount: personIfConnected` does so for a coder. The value is what an agent whose person set nothing may do.

| Level | What the agent may do |
|---|---|
| `read` | read repositories, issues and pull requests |
| `ask` | also change them, each change after the person's yes |
| `write` | the same with no question |

- The person sets `off`, `read`, `ask` or `write` for each agent (`CloudAgentForm.github`). A coder takes `off` and `write` alone. The offer names the levels of each kind.
- No level merges, deletes or changes the settings of a repository in an agent that only chats.
- Only messages of the person who made the agent use its GitHub. In an account of several members, everyone who may write to the agent uses it. That takes a GitHub App of the agent's own: a person's App never enters such an account.
- `githubAccess` needs a platform and an agent image that know it. An agent in an account of several members needs a platform that knows `githubCallers`: an older one refuses its form. An older image stops at start.
- With `updateExisting` the agents made before get it too.
- **Before a release without the field `github`**, remove the key from the stored forms: that release can't read them.

## The files of a chat

**Off** while `forms.coder.agent` has no `keepFiles`. With it (`30d`, 1 to 365 days), a coder keeps the files of a chat on its computer between messages. The person has two settings for each coder:

| `CloudAgentForm` | What it does |
|---|---|
| `keepFilesDays` | how many quiet days the files of a chat stay. Then they go, **with work that was never pushed**. Left out: the deployment's number |
| `oneChat` | the coder works in one chat only, and the files stay until that chat is deleted |

- A coder with `oneChat` starts no second chat (409 `cloud_agent_one_chat`, with the chat as `threadId`). No other chat may mention it, and no team may have it.
- Chats it had before the switch go on. An edit of a message branches its chat, as before. A run that GitHub starts is no chat, and is not refused.
- A schedule of such a coder goes on in its chat.
- A chat that the retention deletes takes its files along. That needs `A2A_CONTEXT_ERASE` on the coder.
- `keepFiles` needs a platform and an agent image that know it.
- **Before a release without these fields**, remove both keys from the stored forms: that release can't read them.

## When long chats are summarised

An agent replaces the older part of a long chat with a summary. The person has two settings for each agent, of either kind. No key of the deployment turns them on.

| `CloudAgentForm` | What it does |
|---|---|
| `compaction` | `early`, `normal` (the default) or `late` |
| `compactionKeep` | the person's own words for what a summary must keep, up to 2,000 characters. An empty text clears them |

- The orchestrator writes them into the frontmatter of `instructions.md`, and only when they differ from the defaults.
- A chat may [say otherwise](../../compaction-v1.md), and that wins.
- An older agent image ignores the key with a warning in its log.
- **Before a release without these fields**, remove both keys from the stored forms: that release can't read them.

## A coder a person makes

**Off** while `forms` has no `coder`. With it, a person may pick the kind `coder` in `createCloudAgent`. The orchestrator adds the person's instructions and skills to the coder's own. It is not shared: `cloud_agent_not_shareable`.

```yaml
cloudAgents:
  forms:
    folder: { agent: { kind: folder, files: {} }, idleTimeout: 10m }
    coder:
      agent: { kind: coder, githubAccount: personIfConnected, runPodSizeClass: standard, workers: 1 }
      idleTimeout: 10m
```

| Key of `forms.coder.agent` | Rule |
|---|---|
| `runPodSizeClass` | required: the commands run in pods of their own, of this size class of the platform |
| `githubAccount` | required: `personIfConnected` (the App of the person who made it, nobody's until they connect one) or `none` |
| `github` | refused: one App in the form would be the App of every person's coder |
| `files` | `skills/...` alone |

**Before you turn it on**, ask for a proof before a person's first command: [`signup.ownAgents: commands`](../../signup/verify.md#a-persons-own-agents). And let the platform keep each coder to its own pods (the operator chart's `runPods.ownPodsOnly`).
