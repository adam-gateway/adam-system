# Every key: cloudAgents models, skills and limits

| Key | Meaning |
|---|---|
| `models` | the models a person may pick, 1 to 32, in the order the app lists them: an `id` (1 to 64 of `a-z`, `0-9`, `.`, `_`, `-`, unique), a `label` (1 to 80), the platform's `endpoint` and `model` alias, and optionally the model's `contextWindow` in tokens. It replaces the `model.contextWindow` of the kind's form, which every model without its own shares. An agent made before takes the new value when it is saved again, or by itself with `updateExisting` |
| `toolServers` | ids of `toolServers` a person may give their agent, at most 64; each is attached to every new thread of that agent. Absent: none |
| `skills.maxSkillBytes` | most bytes of one skill (description, text and files together): 1 KiB to 16 MiB; `262144` (256 KiB) |
| `skills.maxTotalBytes` | most bytes of all a cloud agent's skills: 1 KiB to 64 MiB, not less than `maxSkillBytes`; `8388608` (8 MiB) |
| `updateExisting` | `true` also writes a changed `forms` or `models` to the agents made before it, each while nobody uses it ([how](cloud-agents-details.md)); `false` |
