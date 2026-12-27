# cloudAgents: limits, instructions, idle

A `limit` needs `auth.mode` `edge` or `jwt_or_edge`, because the tier comes from the edge's stamp. The orchestrator reads the header only on a request the edge authenticated and sends the limit to the platform as `Owner-Agent-Limit`. The header lowers the platform's own limit and never raises it.

```yaml
cloudAgents:
  forms:
    folder: { agent: { kind: folder, files: {} }, idleTimeout: 10m }
  models:
    - { id: m1, label: Model one, endpoint: gateway, model: alias-1 }
  toolServers: [websearch]
  # Optional. Absent: no limit.
  limit:
    tierHeader: x-edge-tier
    tiers: { basic: 2 }
    unknown: 1
```

**Instructions that open a frontmatter block are refused.** The agent engine reads a file whose first line is `---` as settings (tools, model, limits). A create or update whose `instructions` start with such a line (after an optional byte order mark, ending in whitespace) is refused. The answer is `422` `cloud_agent_invalid` with `field` `instructions` and `rule` `frontmatter`. A `---` line later is a Markdown rule and is accepted.

**A cloud agent always sleeps when idle**, after the form's `idleTimeout`. A send to a sleeping agent waits out its wake. The platform holds the request up to 60 s. The A2A client's `call_timeout` is 75 s: the wake plus 15 s for the first answer.

**`updateExisting: true` writes a changed deployment to the agents made before it.** By default an agent keeps the `forms` and `models` of its create or its last save. A new image or a new limit then reaches new agents only. With it, the worker repeats the save of each agent whose form would now differ, with the person's own part as they left it:

- Only while nobody uses the agent: it sleeps, it was stopped, or it cannot run. One that is awake waits. A sleeping agent stays asleep and starts from the new form at its next message.
- One agent at a time. The first pass starts five minutes after the process, then one every five minutes.
- An agent whose model is no longer offered is left as it is, and so are the agents of a person the kill switch blocks.
- The first write also starts a stopped agent, if the agent is older than this setting. Before 0.68.0 a save could stop a sleeping agent by mistake. Every later write keeps a stop.

**Prove a new image on one agent first**: with this on, every agent takes it. To go back, put the old value back. It is written the same way, also to an agent the new image broke.

**In the Helm chart**, `orchestrator.cloudAgents` is this section as given; empty by default, so the feature is off. The chart refuses a value without `orchestrator.provisioner.url`, one that is not a map, and a form that sets `audience`.
