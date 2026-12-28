# Cloud agents (`cloud_agent`, ADR 0131)

- `CloudAgentForm` is what a person fills: kind, title, one-line description, instructions, a model id, tool server ids and up to 1000 `CloudAgentSkill`s. `skill_md()` writes a `SKILL.md`; `summary()` is what a member sees.
- `check_form` checks it against a `CloudAgentOffer` and returns every `FormIssue` at once: a field and a closed `FormRule`.
- `CloudAgentGithub` is what an agent may do with its person's GitHub: `off`, `read`, `ask`, `write`. `levels(kind)` names those a kind can be held to, and `CloudAgentOffer::github_of` what applies.
- `CloudAgentFiles` is how long an agent keeps a chat's files: `OneChat`, or a number of quiet `Days`. `CloudAgentOffer::files_of` says what applies to a form.
- `CloudAgentId` is `k-<owner>-<6 random>`, 33 characters.
- `TierLimits` maps a `Tier` to a limit; an unknown or no tier gets the `unknown` limit. No tier or number is named here.

## Retention

`RetentionClass` is the six classes the retention sweeps remove, the label of `retention_removed_total` (ADR 0094).
