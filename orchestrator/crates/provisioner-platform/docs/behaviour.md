# What it does

- **Names.** The agent is `<kind>-<owner>` (`coder-<owner>`): one per owner and kind, so two first messages at once name one agent. The create is conditional; the platform answers the second `409 already-exists`, read as "it exists". Other `409`s are told apart by the problem `type` (`urn:vymalo:agents:problem:<slug>`):
  - `managed-by-gitops` is `Invalid`; `deleting` is `Deleting`;
  - `conflict`, an unknown slug or a body that is no problem is a transient `Unavailable`.
  - Only `already-exists` is "made". A `409` on a replace (resume) means "read again": after eight rounds, a transient error.
- **Owner routes only.** They answer `404` for another owner's agent, so the adapter cannot read, suspend or delete one. A name held by another owner is `ProvisionError::Invalid`.
- **The form** (model, image, secrets) is the deployment's, given per kind to `PlatformConfig::with_form`. The adapter adds `name`, `owner`, `account` and `suspend` and refuses a form that sets them (`BuildError::BadForm`).
- **A save of a cloud agent keeps its `suspend`** as the platform stores it. The state cannot say it: the platform answers `suspended` for a sleeping agent (`suspend: false`) and for a stopped one (`true`), and it never wakes a stopped one.
- **A refresh of a cloud agent** is a save made for the deployment, not for a person. It writes only an agent that is `suspended`, `blocked` or `degraded`. `degraded` counts only for a fault the runtime names: `ImagePull`, `CrashLoop`, `ConfigRejected` or `MissingSecret`. `digest` is the SHA-256 of the form a save would send.
- **The account** ([ADR 0108](../../../../docs/architecture/09-architecture-decisions.md)) is the `orch_core::AccountId` passed to `ensure_ready` and `suspend`, the two methods that write the agent (`AgentService.spec.account`). It is not the owner key. Every create and replace sends it; a `ready` agent is only read, so one made without it gets it at its next resume or suspend. It names a person: it is in the request body and in no error or `Debug`. The crate logs nothing.
