# keyPledges: work that starts while the person is away

Part of [keyPledges](key-pledges.md). Nobody signs the prompt of a schedule or of a GitHub event ([ADR 0145](../../../architecture/09-architecture-decisions.md)). So the person signs [the statement of a key](key-pledges-statement.md) beforehand, for at most 90 days, under one of these ids:

```text
key_schedule + hex(SHA-256(CBOR["schedule/v1", agent, prompt, "cron", expression, zone])[0..20])
key_schedule + hex(SHA-256(CBOR["schedule/v1", agent, prompt, "at", seconds, ""])[0..20])
key_github   + hex(SHA-256(CBOR["github-app/v1", hook])[0..20])
key_task     + hex(SHA-256(CBOR["task/v1", agent, prompt, model, effort, chat, count, ...tools, ...triggers])[0..20])
```

Every member is a text. `agent` is the agent's own id, never an alias. One space separates the fields of `expression`. `seconds` counts from the Unix epoch. `hook` is the id in the App's webhook address.

Of [a task](../../tasks-v1.md): `model` and `effort` are empty when none was picked. `chat` is `new` or `one`. `count` is the number of `tools`, sorted by their bytes. A trigger is three members, in the person's order: `cron`, expression, zone, or `call`, `ed25519:` or `p256:` and the key's bytes in lower-case hex, and an empty text, or `github`, the repository and the event in lower case, with `:` and the label for `label`. Names are not signed for.

| With | It is |
|---|---|
| `chat`, `Read me the news.`, `0 9 * * *`, `Europe/Berlin` | `key_schedule06da9295f0ae671d7719a13a4c702b1b9fd747ab` |
| the same at `1800000000` | `key_schedule7169d4feb6274abf9e5faa1f83ab9fea3886129c` |
| a task of the first row with the model `fast`, `low`, a new chat each, the tools `search` and `u-1`, and a call of the Ed25519 key of 32 bytes `ab` | `key_task61f0b9c9ef2885ff98602c3cb7ea1e38791546ab` |
| the same with a third trigger, the label `Bug` in `Acme/Shop` | `key_task4d015251e6ad4f4b5240f8c5fcd567a971fb3d21` |
| the hook `hk_1` | `key_github4efa09e7e253646eb6685ee1d90925138ae3b71b` |

- **To make a schedule:** `putKeyPledge` for its id, then `createSchedule`. Without the first: 422 `statement_required`. The orchestrator keeps its clock: `source: "agent"` is 422 `agent_schedules_unsigned`.
- **To go on:** `putKeyPledge` again with a higher revision. Until then the schedule is [held as `unsigned`](../../schedules-v1/refusals.md).
- **To stop:** `deleteSchedule`, which also deletes the statement. Two equal schedules share one, and its limit.
- **Before each run** the orchestrator asks the gateway whether the statement still holds. One that was ended early, for example with the device that signed it, is deleted, and the work is held as `unsigned`. A gateway that does not answer, or is older than the question, holds nothing.
- **At the limit** the gateway answers 402 and the run waits.
- **A GitHub event** with no statement starts a run that waits for its person. The run's `hook.limitKey` is the id to sign for.

An older replica cannot read `unsigned` or a task: turn `schedules` and `tasks` on when every replica runs this version. One task in the store stops the schedules of an older replica.
