# keyPledges: work that starts while the person is away

Part of [keyPledges](key-pledges.md). Nobody signs the prompt of a schedule or of a GitHub event ([ADR 0145](../../../architecture/09-architecture-decisions.md)). So the person signs [the statement of a key](key-pledges-statement.md) beforehand, for at most 90 days, under one of these ids:

```text
key_schedule + hex(SHA-256(CBOR["schedule/v1", agent, prompt, "cron", expression, zone])[0..20])
key_schedule + hex(SHA-256(CBOR["schedule/v1", agent, prompt, "at", seconds, ""])[0..20])
key_github   + hex(SHA-256(CBOR["github-app/v1", hook])[0..20])
```

Every member is a text. `agent` is the agent's own id, never an alias. One space separates the fields of `expression`. `seconds` counts from the Unix epoch. `hook` is the id in the App's webhook address.

| With | It is |
|---|---|
| `chat`, `Read me the news.`, `0 9 * * *`, `Europe/Berlin` | `key_schedule06da9295f0ae671d7719a13a4c702b1b9fd747ab` |
| the same at `1800000000` | `key_schedule7169d4feb6274abf9e5faa1f83ab9fea3886129c` |
| the hook `hk_1` | `key_github4efa09e7e253646eb6685ee1d90925138ae3b71b` |

- **To make a schedule:** `putKeyPledge` for its id, then `createSchedule`. Without the first: 422 `statement_required`. The orchestrator keeps its clock: `source: "agent"` is 422 `agent_schedules_unsigned`.
- **To go on:** `putKeyPledge` again with a higher revision. Until then the schedule is [held as `unsigned`](../../schedules-v1/refusals.md).
- **To stop:** `deleteSchedule`, which also deletes the statement. Two equal schedules share one, and its limit.
- **At the limit** the gateway answers 402 and the run waits.
- **A GitHub event** with no statement starts a run that waits for its person. The run's `hook.limitKey` is the id to sign for.

An older replica cannot read `unsigned`: turn `schedules` on when every replica runs this version.
